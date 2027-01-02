# Command reference

Run `ev-profiler help` for the executable's option list. Start with the [guided investigation](getting-started.md) if you have not used the tool before. This reference defines command-specific behavior; the [model](model.md) defines measurements and selection arithmetic.

```text
ev-profiler [COMMAND] [OPTIONS] FILE...
ev-profiler record DIR [--time-limit TIME] [--template NAME] [--instrument NAME] -- PROGRAM [ARG...]
ev-profiler record DIR [--time-limit TIME] [--template NAME] [--instrument NAME] [--device ID] --attach PID
```

| Command | Operands | Result |
| --- | --- | --- |
| `summary` (default) | FILE | Track inventory, selection, own-cost ranking, presentation (when present), reader notes |
| `presentation` | FILE | Whole-recording toolkit dispatch and display feedback |
| `top` | FILE | Function or source/group costs |
| `tree` | FILE | Top-down call tree |
| `callers` | FILE | Bottom-up caller chains |
| `stacks` | FILE | Highest-cost physical stacks |
| `spans` | FILE | Named intervals or their selected occurrences |
| `diff` | BEFORE AFTER | Change in weights or shares |
| `report` | FILE or BEFORE AFTER | Markdown report |
| `folded` | FILE | Folded stacks from the selection |
| `record` | DIR and target | Save a CPU recording and export |
| `formats` | None | Recognized format names |
| `help` | Optional command | Usage |

When the first argument is not a command, it is the file for `summary`; use `./top` or `summary top` for a file named like a command. Options may appear before, between or after query operands. `--name value` and `--name=value` are equivalent. `--` ends option parsing. Duplicate or inapplicable options are usage errors, except repeatable `--alias` and `--skip`. `-h`, `--help` and `--version` take precedence before `--`.

## Recording a program

A capture directory must not exist. `record` invokes the operating system recorder and saves both the original capture and the export that other commands read.

| | macOS | Linux |
| --- | --- | --- |
| Recorder | `xctrace record --template 'Time Profiler'` | `perf record --sample-cpu -e cpu-clock:u -F 199 --call-graph dwarf,32768` |
| Original | `recording.trace` | `perf.data` |
| Export | `samples.xml` | `samples.perf` |
| Prerequisite | Xcode | `perf` and permission to sample the workload |

Where `kernel.perf_event_paranoid` is above 2, the kernels of some distributions, such as Ubuntu's at 4, let only root, or a program with `CAP_PERFMON`, sample. A mainline kernel treats such a level as 2, which is enough. When `perf` cannot record and the level is above 2, `record` names it as a possible reason and leaves no directory.

`-- PROGRAM ARG...` passes arguments without a shell. A program is resolved by path or PATH; use `./app` for an executable in the working directory. It inherits the caller's environment and working directory. `--attach PID` captures an existing process without stopping it when recording ends. On stdout you see the target program's output (on macOS `xctrace` combines its two output streams); diagnostic messages are on stderr. On macOS the recorder does not forward end-of-stdin, so prefer a file operand or time limit for workloads waiting for EOF.

On macOS, `--template NAME` selects one explicit xctrace template name or
path (quote names containing spaces); omitting it preserves Time Profiler.
`--instrument NAME` adds one explicitly named instrument, if given. No
instrument is added by default; neither option is repeatable. With an
installed Blank template, `--template Blank --instrument 'Time Profiler'`
selects only that intended profiler. The explicit template/instrument
configuration must produce a readable Time Profiler table with CPU samples;
optional signposts alone cannot stand in for a CPU profile. A template with other instruments may save a raw trace
but fail the CPU export; the raw capture is retained. The recorder does not export
GPU or other instrument tables, or guarantee that a custom template limits
all of its instruments to the target process. Choose the template deliberately.
Linux does not accept `--template`, `--instrument` or `--device`.

For an app already running in a booted iOS Simulator, set `udid` to the
Simulator's UDID and `pid` to the app's process ID on that Simulator.

```sh
ev-profiler record capture --device "$udid" --attach "$pid" \
  --template Blank --instrument 'Time Profiler' --time-limit 10s
ev-profiler top capture --sort total
```

On macOS, `--device` requires `--attach`. EV Profiler passes the name
or UDID to xctrace as one argument. Prefer the UDID when names repeat.
Omit the option to record on the host. If xctrace rejects the device,
EV Profiler does not retry on the host.

A capture ends on program exit, positive `--time-limit` (e.g. `250ms`, `5s`, unitless milliseconds), or first Ctrl-C/termination signal. The first signal requests a graceful recorder stop and export; a second exits immediately, leaving any saved capture sans export. On macOS the recorded process runs in a separate group and `xctrace` kills a launched target on stop, with no cleanup opportunity. On Linux terminal interrupts reach the target as well as `perf`. `perf` asks a launched target to terminate and saves once it has ended: one that has not ended 30 seconds after the interrupt is killed, so that the recording is kept. `record` says so when it does. Only the launched process is killed, not what it started: such a child runs on, and can hold an output pipe open after `record` has ended. A time limit stops a launched program, not an attached process. On macOS the limit counts from when `xctrace` has started the recording. If that never happens, `record` interrupts it after twice the limit and another minute. On either system, and after a first Ctrl-C too, a recorder has two minutes to save once it is interrupted. One that is still running is then terminated, killed ten seconds later if need be, and the recording fails. Record one program at a time: Instruments captures that overlap can come back without samples. A successful export returns 0 even if the program exited unsuccessfully or hit a limit; inspect the recorder-status diagnostic rather than interpreting the exit code as the program's status.

Failure rules:

- An existing destination is never used. Invalid target, recorder startup failure or absence of a capture removes the new directory.
- Failed, unreadable, empty, oversized (>4 GiB on Linux, >256 MiB on macOS) or timed-out (120 s) export returns 1 and keeps the original capture. The directory is not readable as a recording until an export exists. Inspect it with the native tool or [export it manually](formats.md).
- A CPU-idle workload may produce no sample; this is a failed export, not evidence of a measured zero-cost profile.

The new directory is private to its owner. Captures can contain symbols, paths, arguments and copies of stack memory; inspect before sharing. Captures themselves have no size limit, so bound duration deliberately. Linux unwinding may stop early, inlined frames remain in callers, and perf export warnings are printed on stderr. No warning does not prove zero lost samples. Keep debug line information in release builds. `record` reports sample count over all threads; queries choose a default track unless instructed otherwise.

## Reading a recording

`FILE` is a path or `-` for stdin (at most one stdin operand). Format detection is automatic; `--format NAME` overrides detection on every query input. Gzip is accepted directly; both compressed and expanded input are limited to 256 MiB. Uncompressed `perf script` text may have 4 GiB, because a long recording has much of it. It is read in blocks and not held in memory. Uncompressed folded stacks are read in blocks too, and still stop at 256 MiB. Use `formats` or the [format reference](formats.md) to discover names.

A directory produced by `record` is read as its export, portable across operating systems with no run selection. Other directory inputs must be Instruments `.trace` bundles, which require macOS and Xcode. The tool invokes `xctrace export` for the Time Profiler and signposts. `--run N` (one-based) selects a bundle run; a multi-run bundle requires it and otherwise lists runs. `--before-run N` overrides the selection for BEFORE. `--run` without a bundle is an error. `--format instruments` is the only explicit format accepted for bundles. If signpost export fails but Time Profiler succeeds, the query continues with a warning.

### Import by pprof label

`--pprof-keep-label KEY=VALUE` keeps only pprof sample messages with one
unambiguous recorded string label exactly matching the nonempty key and value.
It is an **input filter**, not a stack-path or time-window filter: all reading
commands use the resulting subset and percentages have that subset as their
denominator. For a diff or two-file report, the same predicate applies to both
input profiles unless explicitly overridden with `--before-pprof-keep-label KEY=VALUE`.
That override requires a label predicate to define the AFTER scope. The
recordings may be the same file; each side has its own denominator and recorded label.
The default diff compares relative shares; use `--sort weight` to compare
absolute recorded measurements even if the proportions are unchanged.
Capture headers and image catalog still describe the entire input; an aggregate
profile cannot identify the elapsed time spent in a matching phase. Folded text
provides only stacks and weights, so preserve the predicate separately.

```sh
ev-profiler top cpu.pprof --pprof-keep-label phase=parse
ev-profiler diff before.pprof after.pprof --pprof-keep-label phase=parse
ev-profiler diff cpu.pprof cpu.pprof --before-pprof-keep-label phase=parse --pprof-keep-label phase=render
```

Labels may contain private request or workload information. Only the requested
pair and message counts are retained; numeric labels do not match the string predicate, and empty string values, duplicate
requested keys and malformed label fields or invalid string indices cannot match.
An unrelated empty key is not a match and does not invalidate a sample. No regular expressions
or value coercion are applied. No matching messages or no positive matching
measurements is an error. Go runtime context labels currently apply to CPU and
goroutine profiles; other pprof producers can record their own string labels.

`--pprof-keep-num-label KEY=INTEGER` instead selects one exact, explicit
signed 64-bit numeric label with no recorded nonempty unit. No regular expressions,
string coercion, ranges or unit conversions are applied. A missing numeric field,
even if its protobuf default is zero, is not evidence of a numeric zero.
An explicit zero numeric field can match zero; an absent unit or string-table
index zero is unitless for this predicate. Numeric labels carrying a nonempty
unit do not match. The same duplicate/malformed-label safeguards apply.
For example, Go heap and allocation profiles attach raw `bytes` size labels
independently of the sampled measurement weights:

```sh
ev-profiler top allocs.pprof --pprof-keep-num-label bytes=65536
ev-profiler diff allocs.pprof allocs.pprof --before-pprof-keep-num-label bytes=65536 --pprof-keep-num-label bytes=131072 --sort weight
```

The numeric form also has a BEFORE override for comparisons; one predicate
per side, string or numeric, is allowed. The AFTER predicate supplies the default
for BEFORE unless explicitly overridden. The label values are recorded context,
not additional samples or exact unsampled allocation counts.


### Inspect raw signed pprof measurements

`ev-profiler-pprof-weights FILE [--json]` reports the original sample-type declarations
in file order, even when names repeat or there are no Sample messages.
For each type it counts positive, negative and zero messages, sums positive
weights and the magnitude of negative weights separately, and reports the
signed algebraic net. The values are in the **raw declared unit**: no
unit conversion or period-dependent scaling. The command is intentionally
separate from stack queries and accepts only the file (or stdin) and
`--json`.

The companion is opt-in: build it separately so the ordinary profiler
retains its existing release code layout and default feature set.

```sh
cargo build --locked --release -p evp-cli --bin ev-profiler-pprof-weights --features pprof-weights
target/release/ev-profiler-pprof-weights heap-delta.pprof
target/release/ev-profiler-pprof-weights heap-delta.pprof --json
```

To put only the companion on your Cargo bin path, use:

```sh
cargo install --locked --path crates/cli --bin ev-profiler-pprof-weights --features pprof-weights
```

When present and unambiguous, the recorded capture time and duration are
reported too, even for sample-free or signed files. These are header
observations, not an inferred time axis, a capture mode or a guarantee
that two profiles cover sequential intervals.

No stack references or label contents are resolved, and this is not a
complete profile validation or signed function-level diff. The inventory
cannot identify capture mode or prove that no real activity occurred when
the input is sample-free or has net zero. Ordinary profile imports retain
their existing positive-only weight behavior.

### Discover numeric pprof labels

`pprof-num-labels FILE --label-key KEY` lists exact signed unitless numeric
values of one selected key. It measures one raw sample type: the profile's
recorded default (or last when no named default matches), or an exact
`--sample-type NAME` (ambiguous duplicate explicit names are refused).
This uses raw sample type order, not the normalized profile's track
numbers, which can omit unused tracks.

```sh
ev-profiler pprof-num-labels allocs.pprof --label-key bytes --sample-type alloc_space
ev-profiler pprof-num-labels allocs.pprof --label-key bytes --sample-type inuse_space --limit 5 --json
```

Rows rank by selected positive weight, then signed raw value. All eligible
values appear even if their selected weight is zero. The total, matched,
unmatched and unresolved message counts and positive weights cover the
whole input, regardless of row limit (default 20; 0 means all). Unmatched
includes absent labels, strings, omitted numeric fields and nonempty
units. Unresolved includes invalid labels or duplicate requested keys;
those messages cannot match. One explicit numeric label with absent or
empty unit can match; an omitted numeric field cannot be inferred as zero.
Zero and negative selected measurements contribute message counts, not
positive weights.

The inventory refuses more than 4096 distinct eligible values, even when
a shorter output was requested. At most four million raw input sample messages are scanned (the inventory limit counts messages, not per-track model samples); the input byte limit applies before and after gzip decompression. It does not resolve stack location IDs,
open binaries, infer allocation counts, or retain values from unrelated
keys. It is a read-only measurement inventory, not proof of valid stack
references. Only the requested key and raw numeric values are exposed;
review them before sharing. `--track`, stack filters, and existing import
label predicates do not apply to this separate command.

## Selecting

Selections apply track, range, occurrence windows, stack filters, then `--skip`. See [model](model.md#select-before-counting) for their exact meaning.

| Option | Syntax and effect |
| --- | --- |
| `--track SELECTOR` | One-based comma-separated track numbers, `all` compatible tracks, or `prefix:TEXT` for all track names beginning with a nonempty, case-sensitive literal prefix. Compatibility means same kind, unit and event; explicit selections (numbers or prefix) must all agree. The format preference/default selects one track without this option. |
| `--range START..END` | Half-open interval on the normalized recording clock. Bounds use `ns`, `us`, `ms`, `s` (milliseconds by default), with decimals precise to ns. Either end can be omitted. Clip to the recording end; reject inverted or entirely outside ranges. Untimed inputs cannot use ranges. |
| `--during NAME` | All selected occurrences of an exact span name, clipped and unioned as appropriate. Requires a clock. Same-thread span tracks are preferred; otherwise use occurrences from all tracks containing the span. |
| `--longer TIME` | Minimum occurrence duration, inclusive. Requires `--during`. |
| `--nth LIST` | One-based occurrence numbers from `spans --during NAME`; unknown numbers fail. |
| `--labelled TEXT` | Exact span label. |
| `--slowest N` | N longest after other occurrence filters; positive. Nth/longer/labelled are intersected, then slowest is applied. A choice retaining nothing fails. |
| `--focus TEXT` | Keep stacks containing a function name with this case-sensitive substring. |
| `--ignore TEXT` | Drop stacks containing a function name with this case-sensitive substring. Both filters can apply; nonempty text only; module/file are not matched. |
| `--skip TEXT` | Leave the frames of every module whose name contains this case-sensitive text out of the stacks, wherever they are, and charge their cost to what called them. `--skip function:TEXT` does so for functions by name. Repeatable; nonempty text only. Samples and weights do not change. |

The default track comes from the format when possible; otherwise most samples, then marks, then lowest number. Time queries restrict to timed tracks. Span windows favor a track on the same thread as the spans: the preferred track if it is one and holds stacks, then points, then intervals with recorded stacks. When that thread has none of these, the default track is used, which can be another thread. The answer then says so (`other_thread` in JSON), unless the ids leave open that it is the same thread (one is missing or 0, and no other differs). A recording of multiple threads is not necessarily selected in its entirety: always read the selection and compatible-track hint.

### Leave out the kernel and libc

In a profile of waiting, the innermost frames are those of the kernel and libc, so `top` ranks `futex_do_wait` and not the function that waits. `--focus` and `--ignore` choose whole stacks and cannot change that. `--skip` shortens the stacks:

```sh
ev-profiler top waits.perf --skip '[kernel' --skip libc.so
ev-profiler top cpu.perf --skip function:memcpy --skip function:malloc
```

The text is looked for in the module as `top` prints it after the name. `perf` calls the kernel `[kernel.kallsyms]`, which `[kernel` matches and `[kernel]` does not. Input without modules, such as folded stacks, needs `function:TEXT`.

The `Skip` line says how many functions of the recording matched and the share of the weight that was their own cost. `0 functions` is most often a slip in the text; it is not an error, because one side of a comparison may have no such module. A stack that loses all of its frames is listed as `[skipped]`, which is also a group of its own in every `--by`: its module, file and line were recorded and left out, so they are not `(unknown)`. `--function TEXT` does not find it, as it is no function of the recording. Every command that selects takes the option, `folded` and both sides of a comparison included. It changes neither the filters, which see the recorded stacks, nor the rows of `spans`.

The own cost that `--skip` moves to a caller counts with the evidence that the caller's frame has. That can be the line of the call, which was recorded, but not as the innermost frame. It can also be only the line where the caller is defined, which is symbol metadata, or no line at all, which is unknown. `top --by line`, `observed-line` and `inline`, and comparisons by `observed-line`, say how much that is on a `Moved by --skip` line. For a program with a call on line 7 of `app.rs` and samples in the callee on line 17:

```text call.txt
Call graph:
  12 Thread_1
    12 caller (in app) + 1 app.rs:7
      8 work (in app) + 1 app.rs:17
```

```
$ ev-profiler top call.txt --by observed-line --skip function:work
   12  100.00%     12  100.00%          1  app.rs:7
Own source-line evidence: 12 observed, 0 symbol metadata, 0 unknown
Moved by --skip: 8 (66.67%) of this own cost. It counts with the line evidence of the caller, if any, not with that of the innermost frame recorded.
```

In a comparison `--skip` sees the module names as recorded, before `--alias`. To leave out a module that was renamed, give both names: `--skip libold.so --skip libnew.so`. An `--alias` whose OLD module is skipped entirely has nothing left to rename and is an error. See [the model](model.md#leave-frames-out) for the arithmetic.

### Cross-recording spans

`--spans FILE --anchor THERE=HERE` requires both options and `--during`. Use it for a sample recording and a separate span log of **the same run**. `THERE` is an instant on the span file's original clock; `HERE` is that same instant on the sample file's original clock. These are not normalized-clock offsets, and use the same time-unit syntax; a time below zero is written with a leading `-`, as in `--anchor=-5ns=0`. For shared clocks use `--anchor 0=0`. The span format is always detected; these options are not accepted by two-file comparisons/reports. Nothing validates whether the anchor is physically correct. Inspect coverage: in the shipped frame example, `--during paint --longer 4ms --spans frames.spans.json --anchor 94977036182750ns=702864000ns` yields 99.98% coverage; moving HERE 2 ms later yields 77.77%.


### App update intervals associated with Instruments hitches

On macOS, when an existing `.trace` bundle contains both tables, name the run explicitly. The hitch query exports only those tables; the CPU query keeps its usual input and track selection:

```sh
ev-profiler spans recording.trace --hitches-run 1
ev-profiler top recording.trace --run 1 --track 1 \
  --spans recording.trace --hitches-run 1 --anchor 0=0 \
  --during 'NAME_FROM_SPANS'
```

Replace `NAME_FROM_SPANS` with the exact qualified name printed by the first command. A bundle whose exported node run index differs from the requested run number is refused rather than guessed. For the same bundle, both run options must be explicit and equal. For separate exports, confirm the same capture/run and clocks, exactly as for separate files below. Missing or unreadable tables are errors, not empty successful results. The default Time Profiler read and recorder are unchanged.

If you already have separate `hitches.xml` and `hitches-updates.xml` exports from the **same Instruments capture and run**, concatenate the two files. This is an offline span recording, not a new CPU recording or a change to the recorder:

```sh
cat hitches.xml hitches-updates.xml > hitched.xml
ev-profiler summary hitched.xml
ev-profiler spans hitched.xml
ev-profiler top cpu.xml --track 1 --spans hitched.xml --anchor 0=0 \
  --during 'hitched-update pid 42 device "TODO" display "Display 1"'
```

Use the actual qualified name listed by `spans` and the CPU track for the intended process/thread (the example track number is not a default recommendation). The hitch export identifies a process, but does not identify its main thread. The original CPU recording must be from the same capture and use the same original clock for `0=0`. A matching run number alone cannot establish this. `summary` and `spans --json` report matched, unmatched, ambiguous and system hitch counts.

The span is the associated **outer application update**, which can precede the hitch itself; duration of that update, reported hitch duration, and statistical CPU sample weight are different quantities. Multiple hitches or duplicate nested rows do not count an outer update twice; competing distinct outer updates for the same run/device/PID/display/swap are not guessed. Overlapping update intervals select a union of CPU samples. This is attribution to observed update intervals, not proof of what caused a hitch. A valid pair with no matched app updates reports that explicitly instead of fabricating a span.

## Read the output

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
The header identifies the recording and whole-track counts (selected tracks marked `>`). With more than 12 tracks, only summary and spans without `--during` list every track. The other commands list the selected ones, and of more than 12 the heaviest 12; the selection line then says how many there are. JSON has every number. Selection describes the actual denominator, range, windows, sample and mark counts; `During`, `Anchor`, `Coverage`, `Filter` and `Skip` describe additional scope. Row headings include retained/available counts. The [model reference](model.md) defines exact units and rounding. An empty denominator prints `-`; zero costs in tree/diff also print `-`.

`top --by origin` groups by the retained name origin: `named` (ordinary names, including generated event or missing-stack labels), `build_offset` (fallback using a recorded build ID and file offset), and `absolute` (address fallback). Own weights partition the selected measurements; inclusive totals can overlap. Use `--limit 0` for every present category. `diff --by origin` and two-file reports compare these category weights, not code identity: differences can reflect changes in symbolization or capture rather than execution. Module aliases do not apply to this grouping. A named label or build offset is not proof that a local executable was verified.

`top --by line` reports own-weight source-line evidence across the selected data: observed frame sites, symbol metadata fallback, and unknown. These partition the selection even when some rows are omitted; inclusive line weights can overlap. An empty selection prints the usual no-samples message (JSON still reports zero evidence weights). `top --by observed-line` instead groups only observed positive source sites; symbol-derived locations and missing lines share the unknown bucket, with the same evidence partition.

`top --by inline` groups physical frames into `recorded_inline` (positive recorder-reported evidence) and `unknown` (no positive evidence, not a verified non-inlined call). Own weights partition the selection by its leaf. Inclusive weights count each stack once per class it contains, so they can overlap; multiple marked frames do not multiply a stack's contribution. The evidence summary covers all selected weights even with a row limit. These are weights, not call counts or verified machine identities. Only `top` supports this grouping.

Source locations in physical stack listings are observed sites if recorded; a known line from symbol metadata instead is marked `(symbol line)` in text and Markdown; function summaries, trees and callers retain logical identity rather than claiming those are definition lines. Stacks and single-recording report exemplars explicitly mark recorder-reported inline frames as `(recorded inline)`; an unmarked frame is not proof of a non-inlined call. Text function tables disambiguate collisions among visible rows with just enough parent directories. Trees, callers and stacks show the file name alone; JSON retains the full path. Control characters, U+2028/U+2029 and bidi control marks (U+061C, U+200E/U+200F, U+202A–U+202E, U+2066–U+2069) are replaced by U+FFFD in text, errors and folded output, escaped in Markdown and preserved raw only in JSON.

## Toolkit presentation feedback

For a Chrome trace written by EV UI's selection measurement, use
`ev-profiler presentation miss.json` (or add `--json`). The same table
appears in `summary` when the trace contains complete dispatch arguments.
It reports whole-recording display feedback, independently of the CPU
track or selection; `presentation` accepts only reading format/run and
JSON options. A render or GPU completion is not evidence of presentation.

A submitted draw without feedback is **missing**, not proof it was
dropped. Explicit dropped and skipped/unsubmitted states stay distinct.
A draw shown within 1.5 refreshes after its target is on time; zero
intervals cannot be judged. Repeated rows count driver reuse eligibility,
while displayed times are deduplicated. Long gaps use 1.5 times the
slower adjacent interval and list at most ten, longest first.
The wake/undispatched count is only known when the writer indicates
whether the draw requested another frame and the necessary render ends
are present. Old traces may lack these optional fields; mixed or
incomplete, contradictory or reordered dispatch tables are omitted with a reader note.

For an opt-in multi-window EV UI capture, the same command reports each
explicitly selected window separately, including a selected window with
no observed draws. It does not aggregate coincident serials or infer
feedback from rendering. Observed earlier other-window work is measured
as the intersection of its recorded build→render-end hull with the
receiving draw's target→dispatch interval. This is an upper-bound on
observed captured work, not a measurement of causality, actual CPU
occupancy or physical display frame rate. Nested/unknown timing and
missing or overflowing capture data prevent attribution. Incomplete
window feedback is unknown, not zero. The [JSON reference](json.md)
defines the separate optional report.


## Query and output options

| Option | Commands | Default / constraint |
| --- | --- | --- |
| `--json` | Reading commands except folded/report; also formats | Text otherwise; [schema](json.md) |
| `--limit N` | All reading commands except folded and presentation | 20; tree/callers 60; spans 40; stacks/report 10; 0 = no limit |
| `--sort KEY` | Top | `own`, `total`, `name`; default own |
| `--by KEY` | Top, diff, two-file report | function/module/file/origin/observed-line; top additionally line/inline |
| `--min PERCENT` | Tree, callers | 1%; 0–100 with up to four decimals, optional `%` |
| `--depth N` | Tree, callers, stacks | 64/8/12 respectively, positive |
| `--function TEXT` | Top, callers | Case-sensitive function-name substring. `Reader::next` also finds the Rust method `<app::Reader>::next`. Top: the functions to list, not with a `--by` group. Callers: the starting functions; otherwise all with own cost |

`summary` ranks functions with own cost and lists reader notes; other ordinary text queries omit notes. `top` also includes functions with only inclusive cost. `top --function TEXT` chooses rows, not samples: costs and shares are still of the whole selection, whereas `--focus TEXT` drops the stacks without such a function and changes the denominator. Its heading adds up the own cost of every matching function, listed or not, which is the cost of a generic function over all of its instances; inclusive costs can overlap and are not added. Grouped rows use physical source observations where present; unknown file or module is `(unknown)`, unknown line in a known file is `file:?`. A literal group named `(unknown)` or starting with a quote is quoted. Group totals count a stack once even if several frames match.

```
$ ev-profiler top cpu.pprof --by file --sort total --limit 2
Files by total cost (2 of 23)
        own   own%   total  total%  functions  file
       0 ns  0.00%  1.73 s  98.86%          5  runtime/proc.go
  140.00 ms  8.00%  1.71 s  97.71%          4  example.com/workload/main.go
```
`tree` lists retained logical call paths in depth-first, heaviest-child order. The row limit, depth and inclusive share decide what appears. `(N more, WEIGHT)` represents omitted children; text shows it only when their sum reaches the minimum, JSON always includes it. `>` compresses a single displayed child carrying all parent cost, without advancing indentation.

```
$ ev-profiler tree cpu.pprof --min 30 --depth 2
Call tree (2 of 91 paths, down to 30% of the selection)
   total   total%  own  function
  1.75 s  100.00%    -  (all)
  1.71 s   97.71%    -    runtime.main  workload proc.go:153
  1.71 s   97.71%    -    > main.main  workload main.go:80
                            (3 more, 1.71 s)
```
`callers` starts from own cost and walks outward, with the same row cut/display conventions. Use `--cost total` to start at a function with inclusive cost even if no sample ends there. For recursive stacks, the outermost occurrence of each matching logical function supplies the caller chain; each sample counts once for that function, matching `top --sort total`. Different starting functions can account for the same sample, so their weights (including the omitted-starting-function sum) are not a partition of the selection. The omitted-starting-function sum is an exact integer and may exceed 64 bits in total mode; if it does, text uses exact base units (ns, B, or counts). JSON sets `callers.cost` to `total` in inclusive mode; the absent field means own cost. When no row is listed the output says why: every matching function is below `--min`, matching functions have inclusive cost only (also `callers.without_own_cost` in JSON), or none matches.

```
$ ev-profiler callers cpu.pprof --function blockSHA2 --depth 2
Callers (bottom-up, down to 1% of the selection)
        own    own%  function
  410.00 ms  23.43%  crypto/internal/fips140/sha256.blockSHA2  workload sha256block_arm64.s:15
  410.00 ms  23.43%  > crypto/internal/fips140/sha256.block  workload sha256block_arm64.go:23
                       (1 more, 410.00 ms)
```
`stacks` displays physical sequences leaf first, limits depth and reports omitted frames.

```
$ ev-profiler stacks cpu.pprof --limit 1 --depth 2
Heaviest stacks (1 of 101, leaf first)
        own    own%  function
  220.00 ms  12.57%  crypto/internal/fips140/sha256.blockSHA2  workload sha256block_arm64.s:24
                       crypto/internal/fips140/sha256.block  workload sha256block_arm64.go:25
                       (7 more frames)
```
`spans FILE` is unselected: it cannot take track, range or stack-filter options. It ranks names by duration. With `--during` it lists selected occurrences by start, each with the samples and weights contributed before stack filters. The `#` column identifies `--nth` values.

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
`folded` emits one line per physical call path with own cost, root-to-leaf names joined by semicolons, a space and exact weight. In a frame, semicolons become colons, whitespace runs become one space and unsafe characters become replacement characters. A leading `#` or U+FEFF (byte order mark) at the start of a stack also becomes a replacement character, so reimport does not treat the name as a comment or file marker. Normalized names can coincide; this format preserves weights, not original symbol identities. There is no header. Output streams through a bounded buffer after input and selection validation; the complete encoded output is not retained in memory. Nonempty output can be imported again as folded stacks (without original metadata), subject to normal input and model limits, including the 256 MiB input budget. Large exports can exceed that budget.

### Retained instant marks

`marks FILE` lists marks retained by the importer, including Go log
points and any interval boundaries imported as individual marks. It
defaults to every clocked track; `--track all` is equivalent. Explicit
track numbers or a name prefix must refer to clocked tracks, but these
tracks need not measure the same units because no weights are combined.
An aggregate-only recording has no clock for this query.

```sh
ev-profiler marks timeline.json --limit 20
ev-profiler marks timeline.json --track 1,3 --range 100ms..250ms --json
ev-profiler marks go-trace.json --go-task 1 --json
```

Rows are chronological with ties in recording track order, then the
original order within the track. The range is half-open on the common
recording clock; open bounds use the recording extent. A valid range
with no marks returns an empty result. The text and JSON show exact
relative nanoseconds and the exact original clock origin; add that origin
(`recording.origin_ns` in JSON) for the original clock timestamp. A mark has no elapsed weight and cannot establish a paired
interval or causal relationship. Tagged Go log instants can retain their
raw recorded task ID; it is displayed as decimal text and omitted if
unknown. This is not a task join or a unique request ID in another trace. Use `--go-task ID`
to retain only marks with the exact recorded unsigned decimal ID (leading
zeros are accepted and normalized). Raw sentinel values 0 and
18446744073709551615 can be selected but do not identify individual requests.
Unrecorded task IDs cannot match; a valid scope with no match reports zero
rows and the explicit filter. The exact total counts matching marks before
the row limit; no elapsed cost or causal relationship is inferred.
The command does not calculate sample
costs. Its default row limit is 20; `--limit 0` asks for all matching
rows and may produce a large output. Stack filters, span windows and
aggregate label selectors do not apply.

## Comparing two recordings

`diff BEFORE AFTER` applies the selection options to both files. `--before-track SELECTOR`, `--before-range START..END` and `--before-run N` override the corresponding choices for BEFORE. `--before-nth LIST`, `--before-longer TIME`, `--before-labelled TEXT` and `--before-slowest N` choose the occurrences of `--during` on BEFORE. With one of them BEFORE takes only those given and none of `--nth`, `--longer`, `--labelled` and `--slowest`, so `--slowest 20 --before-longer 0` compares the 20 longest with every occurrence: each is at least 0 ns long. Units must match and stated events must agree when present on both; kinds may differ. Match named functions by name, module and name origin, not location. If multiple distinct active model symbols (including inclusive-only callers) share a named key on either side, a diagnostic counts coalesced groups (including unchanged and undisplayed groups), and changed rows mark the affected side. This can conceal changes within a group. Use individual top rows or compare by file when appropriate; this is not a count of discarded raw names or proof of distinct machine code. `--alias OLD=NEW` (repeatable) renames modules of BEFORE; reject an OLD with no function in its selected data. A file or origin comparison cannot accept module aliases. Aliases apply before grouping; group totals deduplicate stacks even when several old modules map to one.

`--each` (also in a two-file `report`) compares one occurrence of `--during` with one: it divides the weights of each side by the number of occurrences that were chosen there and reach into the range and into the time from the first to the last sample of the selected tracks. The others are left out of the number and counted in a line of their own. Rows are then ranked by the change of this mean unless `--sort share` asks otherwise; shares do not change by it. It needs `--during`. Any unit has a mean: samples and counts print with two decimals. Use it to ask what slow occurrences of a span spend more of:

```
$ ev-profiler diff frames.xml.gz frames.xml.gz --during paint --slowest 12 --before-longer 0 --each --limit 2
Mean weight of one occurrence: 2.27 ms before (of 120), 9.00 ms after (of 12), +6.73 ms.
Change in own cost for one occurrence, by weight (2 of 4 changed; 4 unchanged)
     before      after      change    share  function
    2.13 ms    8.33 ms    +6.20 ms  -1.53pp  spin  frames
  108.33 us  583.33 us  +475.00 us  +1.70pp  mach_absolute_time  libsystem_kernel.dylib
```

One of the 12 longest takes 6.20 ms more of `spin` than an average one, although its share is smaller. `--before-longer 0` is every occurrence, the 12 longest too; `--before-nth` can name the others. See [the model](model.md#comparing-per-occurrence) for what the mean counts.

When both arguments name the same saved regular file with exactly the same
path spelling and identical import options, a diff or two-file report
imports it once and makes independent selections over that one snapshot.
This avoids loading the same recording twice, for example when comparing
ranges in a saved execution trace. Different label filters, streams, final
path components that are symlinks, and trace bundles are still imported
separately. Save the recording before comparing it: this is not an atomic
snapshot of a live changing file.

For recordings independently known to use the same source coordinates,
`diff BEFORE AFTER --by observed-line` (also two-file `report`) compares
only explicitly observed positive source locations by exact recorded file and
line. It ranks own cost only, supports share or weight, and rejects aliases
and `--cost total`. Unknown and symbol-derived locations share the unknown
bucket and remain in the full selection's denominator. Inclusive costs in
JSON count stacks once per visited group, not additional own weight. The
coordinates are not verified against source files or artifacts, and recorded
basenames may collide. Do not treat line matches across edits as code identity.


Select a worker group by its shared track-name prefix, independently in each recording:

```sh
ev-profiler diff before.perf after.perf --track "prefix:worker "
```

Quote spaces or punctuation that belong to the prefix. This selects tracks, not function names (`--focus` filters stacks), and reports the exact track numbers for each input in JSON. A prefix with no match or incompatible measurements is an error.

`--by module` or `--by file` compares labels instead of function identities. A file group uses the full recorded path. Group names can hide changed code; the comparison includes weighted unknown-key diagnostics for leaf own cost and, with total cost, stacks with unknown keys anywhere, before row limits including unchanged rows. JSON exposes `diff.by` and `diff.unknown`; groups have names and empty module fields, and no address matching. Two-file reports retain separate function tables for context.

```
$ ev-profiler diff mutex.pprof block.pprof --by file --limit 2
...
The selections differ in weight (38.34 ms, 148.16 ms): share shows the mix, change shows the cost.

Change in own cost per file, by share (2 of 4 changed; 8 unchanged)
    before     after     change     share  file
  38.32 ms  38.25 ms  -69.23 us  -74.14pp  sync/mutex.go
         -  88.11 ms  +88.11 ms  +59.47pp  runtime/chan.go  (new)
```
Unnamed pprof frames can match by recorded build ID, file offset and module when all exist. Different builds do not match those offsets; affected new/gone locations are counted before row limits. Absolute-address labels from pprof, perf or sample match only address labels in the same module (with aliases applied). An address can move or be reused by different code; the tool reports address-location counts even for unchanged weights. Do not interpret these matches as proof of function identity. The tool also reports differing recorded build identities for shared basenames when both recordings have comparable catalogs. This advisory whole-recording check does not change function matching. Use JSON for counts of equal, different and unresolved recorded identities; an incomplete catalog cannot establish an unambiguous comparison.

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
| Option | Meaning |
| --- | --- |
| `--cost own` (default) / `total` | Exclusive versus inclusive cost. Totals overlap; changes do not sum across inclusive rows. |
| `--sort share` (default) | Absolute magnitude of `a/A - b/B` in percentage points, where `A, B` are selected weights and `a, b` row costs. |
| `--sort weight` | Absolute magnitude of `a - b` in the track's unit. |
| `--limit N` | Bound changed rows displayed, not the count of changes. |

Ties order by name then module. Unchanged means unchanged in the chosen sorting measure. `(new)`/`(gone)` means no cost (own or total) on one side. A nonzero share change rounding to zero prints `+<0.01pp` or `-<0.01pp`. The weight warning appears when selections differ by more than one tenth of the larger. Empty selections cannot compare shares; `--sort weight` can still compare exact weights (share printed `-`). Inlining can move own cost into callers; inclusive cost provides a different view. It is not automatically comparable across changed workloads.

## Markdown reports

`report FILE` includes a headline about the hottest functions, selection, ranked own costs, five heaviest physical stacks (up to six frames, with source basenames and known lines), and notes. `report BEFORE AFTER` includes the largest change, both selections, the diff table, both function tables and notes. The report accepts reading/selection options and `--limit`; the two-file version also accepts diff options. Recording text is inline-code escaped for backticks, bars, backslashes and control characters.

```
$ ev-profiler report mutex.pprof
# Profile of `mutex.pprof`

`sync.(*Mutex).Unlock` accounts for **99.96%** of the own cost (38.32 ms of 38.34 ms).
The top 2 functions account for **100.00%** of it.
...
```
## Exit status and errors

For queries: 0 = answer printed; 1 = read, selection, comparison or write failure; 2 = invalid usage. A consumer closing a pipe early is not an output failure. A successful early-closed pipe (for example, `head`) does not mean the complete answer was consumed. A write or flush failure can leave partial output: when saving a complete answer, write to a fresh temporary file and only use it after the command succeeds without a short-circuiting consumer. Read/select/compare failures leave stdout empty and print a contextual `ev-profiler: MESSAGE` on stderr; usage errors add a help hint. An empty valid selection in summary/top/tree/callers/stacks prints a no-samples message and returns 0. Recording exit codes have the separate meaning documented above.

```
$ ev-profiler top nope.pprof
ev-profiler: nope.pprof: cannot read the recording (No such file or directory (os error 2))
$ ev-profiler top frames.xml.gz --during paint --nth 500
ev-profiler: frames.xml.gz: no occurrence of "paint" has the number 500: there are 120. The spans command lists them
$ ev-profiler top cpu.pprof --min 2
ev-profiler: top does not take --min
Try: ev-profiler help
```
