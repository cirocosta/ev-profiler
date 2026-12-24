# The command line

`ev-profiler` opens a recording of a program (a CPU, allocation or lock
profile in one of nine formats), selects a part of it and answers one
question about that part. It prints text for a person, JSON for a
program (`--json`, see [json.md](json.md)) and Markdown for a pull
request (`report`). Text and JSON render the same answer: text rounds
and shortens, JSON is exact.

```
ev-profiler [COMMAND] [OPTIONS] FILE...
ev-profiler record DIR [--time-limit TIME] (-- PROGRAM [ARG...] | --attach PID)
```

| Command | Files | Answers |
| --- | --- | --- |
| `summary` | 1 | what the recording holds, what is selected, the hottest functions |
| `top` | 1 | which functions, modules or files cost the most |
| `tree` | 1 | where the cost goes, from the outermost callers down |
| `callers` | 1 | which chains of callers lead to the hot functions |
| `stacks` | 1 | which whole call stacks cost the most |
| `spans` | 1 | which spans the recording has; with `--during`, the occurrences of one |
| `diff` | 2 | what changed from BEFORE to AFTER |
| `report` | 1 or 2 | the same as Markdown: one recording, or what changed between two |
| `folded` | 1 | the selection as folded stacks, for other tools |
| `record` | 0 | nothing: it [records a program](#recording-a-program) into a new directory, which is then a FILE |
| `formats` | 0 | the names of the input formats |
| `help` | 0 | the usage text |

The first argument names the command. When it is not a command name the
command is `summary` and the argument is its file: `ev-profiler FILE`.
A file named like a command is written `./top` or `summary top`. Two
files without a command are a command that was mistyped, and the
message says so.
Options stand before, between or after the files. `--name value` and
`--name=value` are the same, and `--` ends the options. An option that
the command does not take is an error, and so is an option given twice
(`--alias` excepted). `-h`, `--help` and `--version` win wherever they
stand before `--`. The files of the examples are under
`crates/import/tests/fixtures/`, and `...` marks lines cut from an
output.

## Recording a program

```
ev-profiler record DIR [--time-limit TIME] -- PROGRAM [ARG...]
ev-profiler record DIR [--time-limit TIME] --attach PID
```

`record` runs the system's recorder, `xctrace` of Xcode on macOS and
`perf` on Linux, and keeps what it wrote in the new directory DIR. DIR
is then a recording that every other command reads:

```
ev-profiler record before -- ./app input.txt
ev-profiler top before
ev-profiler record after -- ./app input.txt
ev-profiler diff before after
```

| | macOS | Linux |
| --- | --- | --- |
| recorder | `xctrace record --template 'Time Profiler'` | `perf record --sample-cpu -e cpu-clock:u -F 199 --call-graph dwarf,32768` |
| the capture in DIR | `recording.trace` | `perf.data` |
| the export in DIR, which is what is read | `samples.xml` | `samples.perf` |
| needs | Xcode | `perf`, and an account that may sample its own processes |

**The target.** After `--` come the program and its arguments, which
reach it as they were given: no shell reads them. The program is a path,
or a name that is looked up in `PATH`: one in the working directory is
`./app`, not `app`. It must be a file that can be run. It runs in the
working directory and with the environment of `ev-profiler`.
`--attach PID` records a process that runs already and leaves it
running.

**The streams.** Standard output is the program's. `ev-profiler` writes
only to standard error, and last the number of samples and where they
are. On macOS `xctrace` passes on both output streams of the program
together, so what the program writes to standard error arrives on
standard output. The program reads the standard input of `ev-profiler`,
but on macOS `xctrace` does not pass on its end: a program that reads
until the end of its input, such as `cat`, never ends there. Give such
a program its input as a file that it opens, or a `--time-limit`.

**When it stops.** A recording ends when the program ends, at
`--time-limit TIME` (written as a bound of `--range` is: `5s`, `250ms`),
or at Ctrl-C. In each case what was recorded until then is exported and
kept, and the exit status is 0: it says that a recording was made, not
how the program ended. A program that fails, or that the limit stops, is
still recorded, and a line says so with the recorder's own status:
`xctrace` gives the same one for both. At the time limit a program that the
recorder started is stopped.

An interrupt or a termination signal that is sent to `ev-profiler`
alone, as `kill` or a supervisor does, ends the recording in the same
way: the recorder is interrupted once, and what it saved is exported. A
second signal, or a second Ctrl-C, ends `ev-profiler` at once, and the
capture, if the recorder got to write it, stays without an export.

On macOS the program runs in a process group of its own, so Ctrl-C
does not reach it: `xctrace` kills it when the recording stops, and the
program gets no chance to clean up. On Linux the program gets the
interrupt of the terminal as `perf` does.

**When it fails.** The exit status is 1, and what is left depends on
how far the recording got:

- DIR exists: nothing is started. A recording never goes into a
  directory that holds something.
- The program is not found or cannot be run, the recorder cannot be
  started, or it ends without a capture (no permission to sample, no
  such process): DIR is removed, so the same command can be given again.
- The export fails, takes more than 120 seconds, is larger than 256 MiB,
  cannot be read or holds no sample: the capture stays in DIR and the
  message names it. Open it with Instruments or `perf report`, or
  [export it by hand](formats.md). DIR is then not a recording, and a
  command that is given it says where the capture is. A program that
  uses no CPU while it is recorded, such as `sleep 1`, leaves a capture
  without a sample and fails in this way.

**What to know.** DIR is made for its owner alone: a capture holds
function names, paths and arguments, and on Linux copies of stack
memory. Check it before sharing. A capture has no size limit: on Linux
it grows by about 6 MiB for each busy CPU each second. `xctrace` takes
a few seconds to start and to save, around the time that is recorded.
On Linux the export leaves inlined frames in their callers and Rust
names to the reader, and a stack can stop early where unwinding fails;
keep symbols in release builds. What `perf script` says beside its
output, such as lost events, is shown as `ev-profiler: warning:` lines:
a quiet export does not show that every event was captured. The number
of samples that `record` prints counts every thread, and a command that
reads selects one track unless `--track all` is given.

## Reading a recording

FILE is a path, or `-` for standard input (one file per command at
most). The format is detected; `--format NAME` reads every FILE as that
format instead. `ev-profiler formats` prints the names: `pprof`,
`folded`, `sample`, `perf-script`, `chrome-trace`, `cpuprofile`,
`firefox`, `speedscope`, `instruments`. Gzip is read as it is, from a
file or a pipe. A recording larger than 256 MiB, compressed or expanded,
is refused. [formats.md](formats.md) says what each format gives.

A FILE that is a directory which `record` made is read as the export in
it, `samples.perf` or `samples.xml`, on any system. It has no runs.

Any other FILE that is a directory is an Instruments `.trace` bundle, and
its name must end in `.trace`. `ev-profiler` does not open the bundle: it
runs `xctrace export` for the time profile and the signposts of one run,
so a bundle needs macOS with Xcode. A bundle of several runs needs
`--run N`, counted from 1; without it the command fails and lists the
runs. With two files, `--run` goes to the files that are bundles, and
`--before-run N` replaces it for BEFORE. `--run` without a bundle fails
with `run N was asked for, but only a .trace bundle has runs`. When the
signposts cannot be exported and the time profile can, the command goes
on and first writes `ev-profiler: warning: ...` to standard error. What
`xctrace` exports has one format, so `--format` with a bundle takes
`instruments` and nothing else.

## Selecting

Every command that reads a recording computes its answer from one
selection: some tracks, a stretch of the clock, optionally the
occurrences of a span, optionally a filter on stacks. They apply in that
order. [model.md](model.md) defines tracks, spans and costs.

**Tracks: `--track LIST`.** LIST is track numbers joined by commas, or
`all`. Numbers start at 1 and are the `#` column of the tracks table.
Without `--track`, one track is selected: the one the format prefers
(the `cpu` time of a Go CPU profile, not its sample count), and
otherwise the track with the most samples, then the most marks, then
the lowest number. This matters because every share is a share of the
selection: in a recording of many threads the default answer is about
one thread. The text says so with a line such as
`1 more track measures the same: --track all`. `--track all` selects
that default track and every track of the same kind, unit and event. The
tracks of a list must agree in those three, or the command fails with
`tracks 1 and 2 differ in kind, unit or event and cannot be added`.

**Range: `--range START..END`.** The range is on the recording clock,
where 0 is the first tick of the recording. A bound is a decimal number
with a unit `ns`, `us`, `ms` or `s`; without a unit it is milliseconds.
Fractions go down to one nanosecond (`1.5ms`, not `1.5ns`). A bound may
be left out: `..2s` starts at 0 and `250ms..` runs to the end. START is
inside the range and END is not: a sample at exactly END is left out.
An interval that crosses a bound counts with the part of its weight
that is inside. An END past the end of the recording is cut to it, and
a range with nothing inside fails with
`the range is outside the recording, which is LENGTH ns long`. A START
that is not below END is a mistake on the command line. A range needs a
clock: without `--track` only tracks with timestamps are considered, and
a recording of weights alone, such as a pprof profile, fails with
`a range needs a clock. No track of this recording has timestamps`.

**Spans: `--during NAME`.** The selection is narrowed to the windows in
which a span named exactly NAME was open: a frame, a phase, a signpost
interval. Costs add up over all its occurrences. Three options choose
among them: `--longer TIME` keeps those at least this long (`4ms`; no
unit is milliseconds), `--nth LIST` those with these numbers, as
`spans --during NAME` prints them, and `--labelled TEXT` those whose
label is exactly TEXT. An occurrence must pass all that are given.
`--slowest N` then keeps the N longest of what is left, wherever it
stands on the line. A choice that keeps nothing fails, and so does a
number that no occurrence has. With `--range`, an occurrence is cut to
the range, and one outside it is counted as outside.

Spans and samples go together by thread: two tracks are of one thread
when both state a thread id and their thread and process ids are equal.
Without `--track`, a `points` track of a thread that has the span is
selected when there is one. When a selected track is of such a thread,
only that thread's occurrences are used and numbered. Otherwise those of
every track that has the span are used, so the samples of a worker can
be asked what ran during the frames of the UI thread.

**Spans of another recording: `--spans FILE --anchor THERE=HERE`.** The
spans are taken from FILE alone, for a sampler and a log of spans that
recorded the same run. Each option needs the other and `--during`. The
anchor is one instant that both recorded: THERE as the clock of FILE
writes it, HERE as the clock of the recording writes it. Both are times
of the files' own clocks, not offsets from their start, and a time
without a unit is milliseconds. Files that share a clock say so with
`--anchor 0=0`. The format of FILE is always detected. `diff` and
`report` with two files do not take the two options.

Nothing checks the anchor, and a wrong one gives an answer that looks
right. The `Coverage` line is the check. `frames.spans.json` is a log of
the run that `frames.xml.gz` sampled, and with `--during paint
--longer 4ms --spans frames.spans.json` the anchor
`94977036182750ns=702864000ns` gives a coverage of 99.98%. A HERE that
is 2 ms later gives 77.77%.

**Filter: `--focus TEXT`, `--ignore TEXT`.** `--focus` keeps the stacks
with a function whose name contains TEXT, and `--ignore` drops them.
TEXT is plain text, case-sensitive, matched anywhere in the name. It is
not a pattern, and the module and the file are not looked at. Empty text
is an error. With both options, a stack must pass both.

## Reading the text form

```
$ ev-profiler frames.xml.gz --during paint --slowest 3 --limit 2
frames.xml.gz: instruments, 1.56 s recorded, 2 tracks, 34 functions

     #  kind       unit  samples     weight  name
  >  1  points     time      394  394.00 ms  Main Thread (0x2dd581) (frames, pid: 18170)
     2  intervals  time      593  390.34 ms  signposts · Main Thread (0x2dd581) (frames, pid: 18170)

Selection: track 1, 3 windows (27.01 ms): 27 samples, 27.00 ms
During: 3 of 120 occurrences of "paint" on track 2: the 3 longest
Coverage: 3 of 3 windows hold samples; the samples weigh 99.98% of the windows' time
Time is the statistical weight of samples, not a measured duration.

Functions by own cost (2 of 2)
       own    own%     total   total%  function
  24.00 ms  88.89%  27.00 ms  100.00%  spin  frames frames.c
   3.00 ms  11.11%   3.00 ms   11.11%  mach_absolute_time  libsystem_kernel.dylib
...
```

| Line | Says |
| --- | --- |
| the first line | the path as given (`stdin` for `-`), the format, the length of the recording clock when a track has one, the number of tracks and of distinct functions |
| the tracks table | `>` marks the selected tracks. `samples` and `weight` are of the whole track, whatever is selected. Past 12 tracks, only `summary` and `spans` without `--during` list them all; the others list the selected ones and say how many more there are |
| `Selection:` | the tracks; `all of it`, or `from START to END` with `--range`; `N windows (TIME)` when `--during` narrowed it; then what it holds: samples on a `points` track, intervals on an `intervals` track, stacks on an `aggregate` one, marks when there are any, and the weight. This weight is the whole of every share below |
| `During:` | the chosen and the found occurrences, the tracks they are on, the file with `--spans`, and the choice |
| `Anchor:` | with `--spans`, the two times of the anchor in nanoseconds |
| `Coverage:` | how many windows hold a sample; then how many hold none, how many lie before the first or after the last of the samples, and how many more lie outside the range, each when it is not 0. For a `points` track of unit time it ends with the weight of the samples as a share of the windows' time, which short windows can push past 100% |
| `Filter:` | what `--focus` and `--ignore` kept: `Filter: focus "paint": 20 of 28 samples, 71.43% of the weight` |
| `Time is the statistical weight ...` | the selection is of `points` tracks of unit time |
| a heading such as `Functions by own cost (2 of 2)` | how many rows are shown of how many there are. Rows are never cut without a count |

A weight prints in the unit of its track. Time is `N ns` below 1,000 ns,
then `N.NN us`, `N.NN ms` and `N.NN s`; seconds are the largest unit.
Bytes are `N B`, then `N.NN KiB`, `N.NN MiB` and `N.NN GiB`, in steps
of 1,024. Samples and counts are whole numbers, and the selection line
puts the word `weight` before them. Decimals are rounded half up. A
share is `part * 100 / whole` with two decimals. A share that is not
zero never prints as `0.00%` but as `<0.01%`, and one below the whole
prints as `99.99%`, never `100.00%`. A share of an empty whole prints
as `-`. In `tree` and `diff` a cost of zero prints as `-`.

A function prints its name, then two spaces and the module and source
when known (`workload main.go:80`). The source shows the file name and
the line when it is known: the line where the function starts, or in physical stack listings
for [perf with source lines](formats.md#perf-script), the line of the
observed instruction or call site. Function summaries, trees and callers
combine those sites and do not claim a definition location. In the function tables of `summary`, `top` and
`report`, rows with the same name, module, file name and line show just
enough parent directories to tell them apart. Only visible rows count.
Trees, callers and stacks keep the file name alone. JSON retains full paths.

In names that come from a recording, each control
character, the line and paragraph separators (U+2028, U+2029) and each
mark that sets the direction of text (U+061C, U+200E, U+200F, U+202A to
U+202E, U+2066 to U+2069) prints as U+FFFD, so a name cannot break a
line, color a terminal or reorder what it shows. A message about a
recording on standard error and the frames of `folded` get the same
treatment, and `report` writes these characters as escapes. Only
`--json` carries the raw name.

## The commands

| Option | Commands | Meaning | Default |
| --- | --- | --- | --- |
| `--json` | all but `folded`, `report`, `help` | print [the machine form](json.md) | text |
| `--limit N` | all that read, but `folded` | at most N rows; `0` is no limit | 20; `tree`, `callers` 60; `spans` 40; `stacks`, `report` 10 |
| `--sort KEY` | `top` | `own`, `total` or `name` | `own` |
| `--by KEY` | `top`, `diff`, two-file `report` | add up by `function`, `module` or `file`; `top` also accepts `line` | `function` |
| `--min PERCENT` | `tree`, `callers` | leave out rows below this share of the selection; 0 to 100, at most 4 decimals, with or without a `%` | `1` |
| `--depth N` | `tree`, `callers`, `stacks` | at most N levels, from 1 | 64; `callers` 8; `stacks` 12 |
| `--function TEXT` | `callers` | start at functions whose name contains TEXT | all with own cost |

**`summary`** lists every track, then the functions with a cost of their
own, by own cost, then the notes of the recording as `Note:` lines. No
other command prints the notes. The example above is a summary. The
examples below leave out the head of the output, down to the selection.

**`top`** lists every function with a cost, also those that only call
others. With `--by module` or `--by file` a row is the functions of one
module or file together. With `--by line`, each row groups by source
file and line: observed instructions and call sites for perf with
`srcline`, function definition lines when no observed location is available and a definition is known.
The total counts a stack once, however many frames in the group are on it.
An unknown line in a known file is shown as `file:?`; frames with no known file share `(unknown)`, even if a line number was recorded. Functions of no known module or file share
the row `(unknown)`. A module or file whose own name is `(unknown)`, or
starts with a quote, is printed in quotes, so it is not taken for that
row.

```
$ ev-profiler top cpu.pprof --by file --sort total --limit 2
Files by total cost (2 of 23)
        own   own%   total  total%  functions  file
       0 ns  0.00%  1.73 s  98.86%          5  runtime/proc.go
  140.00 ms  8.00%  1.71 s  97.71%          4  example.com/workload/main.go
```

**`tree`** prints the call tree depth first, the heaviest child first. A
path is a row when its total is at least `--min` of the selection, it is
within `--depth` levels and `--limit` is not reached. `(N more, WEIGHT)`
stands for the children left out under a row. It is printed when their
sum reaches `--min`; the JSON form always has it. A row behind `>` has
all of the cost of the row above it, which has no other row: it stays at
that row's indent, so a long chain of single calls does not push what it
leads to off the screen.

```
$ ev-profiler tree cpu.pprof --min 30 --depth 2
Call tree (2 of 91 paths, down to 30% of the selection)
   total   total%  own  function
  1.75 s  100.00%    -  (all)
  1.71 s   97.71%    -    runtime.main  workload proc.go:153
  1.71 s   97.71%    -    > main.main  workload main.go:80
                            (3 more, 1.71 s)
```

**`callers`** starts at each function with a cost of its own and prints
the chains of callers under it, the nearest caller first. A row's cost
is the own cost of the starting function that was observed under that
chain. `--min`, `--depth`, `--limit` and `>` mean what they do in `tree`.

```
$ ev-profiler callers cpu.pprof --function blockSHA2 --depth 2
Callers (bottom-up, down to 1% of the selection)
        own    own%  function
  410.00 ms  23.43%  crypto/internal/fips140/sha256.blockSHA2  workload sha256block_arm64.s:15
  410.00 ms  23.43%  > crypto/internal/fips140/sha256.block  workload sha256block_arm64.go:23
                       (1 more, 410.00 ms)
```

**`stacks`** prints the call paths with the largest own cost: the leaf
with the cost, then its callers outward, `--depth` frames at most.

```
$ ev-profiler stacks cpu.pprof --limit 1 --depth 2
Heaviest stacks (1 of 38, leaf first)
        own    own%  function
  410.00 ms  23.43%  crypto/internal/fips140/sha256.blockSHA2  workload sha256block_arm64.s:15
                       crypto/internal/fips140/sha256.block  workload sha256block_arm64.go:23
                       (7 more frames)
```

**`spans`** without `--during` lists the span names of the whole
recording, the one with the most time first. It makes no selection, so
it does not take `--track`, `--range`, `--focus` or `--ignore`. With
`--during` it lists the chosen occurrences in order of start, each with
the samples and the weight that the selected tracks hold of it, before
the filter. The `#` column is the number that `--nth` takes.

```
$ ev-profiler spans frames.xml.gz --limit 2
Spans by time (2 of 3)
  occurrences       time  shortest   longest  tracks  name
          120  390.34 ms   2.50 ms  10.01 ms       2  frame
          120  270.13 ms   1.50 ms   9.00 ms       2  paint
$ ev-profiler spans frames.xml.gz --during frame --slowest 2
Occurrences in order of start (2 of 2)
    #  track      start    length  samples    weight  label
   60      2  758.06 ms  10.01 ms       10  10.00 ms  serial=60
  110      2     1.41 s  10.01 ms       10  10.00 ms  serial=110
```

**`folded`** prints one line for each call path with a cost of its own:
the frames from the root, joined by `;`, a space, and the exact weight.
In a frame `;` prints as `:`, a run of whitespace as one space, and a
character that is not safe to print as U+FFFD. It prints nothing else,
so its output reads back as format `folded`:
`main.contend.func1;sync.(*Mutex).Unlock 38324111` is the first line of
`ev-profiler folded mutex.pprof`.

## Comparing two recordings

`diff BEFORE AFTER` selects on each side by the rules above. The options
that select apply to both sides; `--before-track` and `--before-range`
replace `--track` and `--range` for BEFORE. The two selections must have
the same unit and, when both state an event, the same event. Kinds may
differ. A function is matched by its name and its module. File and line
are not part of the match, so a function that moved in its file still
matches itself. `--alias OLD=NEW` reads module OLD of BEFORE as NEW, for
a module whose name changed. It may be repeated, and an OLD that no
function of the BEFORE selection is in fails.

When most functions are stripped or move between runs, compare their
modules or their files instead, with `--by module` or `--by file`. A row
is then a group, as in `top --by`.

```
$ ev-profiler diff mutex.pprof block.pprof --by file --limit 2
...
The selections differ in weight (38.34 ms, 148.16 ms): share shows the mix, change shows the cost.

Change in own cost per file, by share (2 of 4 changed; 8 unchanged)
    before     after     change     share  file
  38.32 ms  38.25 ms  -69.23 us  -74.14pp  sync/mutex.go
         -  88.11 ms  +88.11 ms  +59.47pp  runtime/chan.go  (new)
```

Two Linux recordings of one workload may name its generated code
differently: `--by module --alias perf-32320.map=perf-32487.map` reads
the two names as one module.

Use an alias only after identifying the corresponding module. It applies
before grouping, so two old modules can become one. A stack contributes
once to each group's total even when several frames match. Equal module
names or source file paths can cover different code. File matching uses
the entire recorded file field and does not accept module aliases.

Grouped JSON includes `diff.by`. Each row uses `name` for the key, empty
when unknown, and leaves `module` empty. Groups compare labels, so no
function addresses enter the match. A two-file report keeps the separate
function tables for context.

If a frame lacks the grouping key, the comparison shows how much
weight has an unknown file or module at the leaf. With `--cost total`
it also shows the weight of stacks with a missing name anywhere.
JSON records both costs under `diff.unknown.before` and
`diff.unknown.after`. These figures include unchanged groups and
groups outside the row limit. Missing names can hide changes between
files or modules.

For unnamed pprof frames, `diff` matches the recorded build ID, file
offset and module when all are available. An alias still renames only
the module. Named functions match across builds as before.

An unnamed pprof, `perf script` or macOS `sample` frame can appear
as an absolute address. These labels match only other address labels
in the same module. A library that
loads at a different address can produce a pair of `new` and `gone`
rows. The same address can also refer to different code. Both `diff` and
`report` count these locations across the two selections before the row
limit, even when their weights are unchanged, and say how many there
are.

An offset in a build matches nothing in another build of the module.
When the two recordings hold a module in different builds, its unnamed
frames are `new` and `gone` rows on both sides, and `diff` and `report`
say how many: the build changed, and what the code did is not known.

```
$ ev-profiler diff mutex.pprof block.pprof --limit 3
...
The selections differ in weight (38.34 ms, 148.16 ms): share shows the mix, change shows the cost.

Change in own cost, by share (3 of 5 changed; 25 unchanged)
    before     after     change     share  function
  38.32 ms         -  -38.32 ms  -99.96pp  sync.(*Mutex).Unlock  workload  (gone)
         -  88.11 ms  +88.11 ms  +59.47pp  runtime.chanrecv1  workload  (new)
         -  38.25 ms  +38.25 ms  +25.82pp  sync.(*Mutex).Lock  workload  (new)
```

With `b` and `a` the cost of a function before and after, and `B` and
`A` the weights of the two selections, `change` is `a - b` and `share`
is `a/A - b/B` in percentage points. A share change that is not zero
and rounds to zero prints as `+<0.01pp` or `-<0.01pp`. `--sort share`,
the default, orders by the size of the share change; `--sort weight` by
the size of `a - b`. Ties go by name, then module. A function that did
not change in the measure of `--sort` is not a row; it is counted as
unchanged. `(new)` and `(gone)` mark a function with no cost at all,
own or total, on one side. The first line of the example is printed
when the two weights differ by more than a tenth of the larger.

`--cost own`, the default, compares what each function cost in its own
frames. `--cost total` compares its total, with everything it called. A
compiler that inlines a function moves its own cost into the caller, and
the total stays where it was. Totals overlap: one change shows in every
function above it on the stack, and the rows do not add up to the
change of the selection. The output says so before the table.

`diff` fails when the units or the events differ
(`the selections measure different things: time before, bytes after`),
and with `--sort share` when a selection is empty
(`the selection of BEFORE holds no samples: there is no share to
compare. --sort weight compares the weights`). `--sort weight` still
compares, and the shares print as `-`.

## The report

`report` writes Markdown to standard output. It takes the options that
read and select, and `--limit`; with two files also `--sort`, `--cost`,
`--by`, `--alias` and the `--before-` options. Text from a recording is written
as inline code with its backticks, bars, backslashes and control
characters escaped.

```
$ ev-profiler report mutex.pprof
# Profile of `mutex.pprof`

`sync.(*Mutex).Unlock` accounts for **99.96%** of the own cost (38.32 ms of 38.34 ms).
The top 2 functions account for **100.00%** of it.
...
```

After these lines, the report of one file holds `## Selection`, a list
of what the text form says in its first lines; `## Functions`, a table
of `--limit` rows by own cost; `## Heaviest stacks`, the five heaviest
call paths with six frames at most; and `## Notes`. For two files the
title is `# Profile of AFTER against BEFORE`, and the document holds the
largest change, both selections, the table of `diff` under a heading
such as `## Change in own cost, by share`, the function tables of AFTER
and of BEFORE, and the notes of both.

## Exit status and errors

For queries, status 0 means the answer is on standard output. Status 1 means that a
recording cannot be read, a selection cannot be made, two selections do
not compare, or the answer could not be written (a full disk; a reader
that went away, such as `head`, is not a failure). Status 2 means that
the command line is wrong. On a failure to read, select or compare,
nothing is written to standard output. Standard error gets one
line, `ev-profiler: MESSAGE`, which starts with the path when it is
about a file. A usage error adds a second line. An empty selection is
not a failure: `summary`, `top`, `tree`, `callers` and `stacks` print
`The selection holds no samples.` in place of their table and exit 0.

```
$ ev-profiler top nope.pprof
ev-profiler: nope.pprof: cannot read the recording (No such file or directory (os error 2))
$ ev-profiler top frames.xml.gz --during paint --nth 500
ev-profiler: frames.xml.gz: no occurrence of "paint" has the number 500: there are 120. The spans command lists them
$ ev-profiler top cpu.pprof --min 2
ev-profiler: top does not take --min
Try: ev-profiler help
```
