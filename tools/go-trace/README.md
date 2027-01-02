# Query Go execution traces

Use this optional converter to find slow calls to `runtime/trace.WithRegion`
or intervals between `StartRegion` and `End`. A region includes time spent
asleep, blocked or waiting to run. Its duration measures elapsed time.
Add `-syscalls`, `-wakes`, `-blocks`, `-runnable`, `-stw`, `-gc-mark` or `-gc-assists` to inspect individual
delays and recorded garbage-collection ranges.
For a saved trace containing CPU stack observations, use the separate
[sample-point exporter](samples/README.md) instead of elapsed intervals.
For a known co-capture, the optional [clock anchor catalog](clocks/README.md)
reports the trace reader’s recorded synchronization clocks without
changing any converted timestamps.
For exact recorded heap-object, heap-goal and Go concurrency observations,
use the separate [metric catalog](metrics/README.md). These values are
not stack weights or an inferred metric timeline.
For recorded incremental GC sweep intervals and byte counters per Go
processor, use the optional [sweep catalog](sweeps/README.md).

From the repository root, use Go 1.26 or later to convert an execution
trace on stdin. The converter uses the pinned `golang.org/x/exp/trace`
reader. The Rust build and CLI do not require Go.

```sh
cargo build --locked
go -C tools/go-trace run . < regions.trace > regions.json
target/debug/ev-profiler spans regions.json
target/debug/ev-profiler spans regions.json --track all --during wait --slowest 1
target/debug/ev-profiler stacks regions.json --track all --limit 0
```

Replace `regions.trace` with a trace from `go test -trace` or
`runtime/trace.Start`. Replace `wait` with a name listed by `spans`.
Use the track number from the summary to inspect one goroutine.

The converter always writes Chrome trace JSON. If you query a large export
repeatedly, specify that known format explicitly to avoid the separate JSON
format-detection pass:

```sh
target/release/ev-profiler summary regions.json --format chrome-trace
target/release/ev-profiler stacks regions.json --format chrome-trace --track all
```

Build the release CLI with `cargo build --locked --release` before timing.
On a Linux/amd64 release build, the median import-and-summary time of one
56.5 MB, 800,163-event test export fell from 303 ms to 230 ms when using the
explicit format. The auto-detected and explicit-format summaries matched.
This saves import work in this measured example, not trace conversion time. Syntax
validation still takes place. Leave detection enabled when the format is
unknown; do not infer a format from the filename alone.

## Reading the result

Each goroutine has one Chrome trace track. The synthetic process ID is 1
and `tid` is the Go goroutine ID. The optional STW and GC mark-assist lanes are
synthetic, not additional goroutines. Regions stay together across OS thread
changes. Begin events retain the Go task ID in `args.task_id` in the
converted file. EV Profiler reads the intervals and names. It does not
use task IDs to join goroutines. For native task begin/end and parent
observations, use the separate [task catalog](tasks/README.md). Selected
log points are optional, as described below.

The converter preserves the reader's nanosecond timestamps as decimal
microseconds. Add `recording.origin_ns` to the endpoints of a query's
`range_ns` to compare them with `go tool trace -d=parsed`. Nested regions
with the same name appear as separate stack frames. The `spans` command
counts the outermost occurrence of that name on each track. Use
`--track all` to rank waits across goroutines. Read the elapsed duration
from the occurrence's range. With several tracks, `--during` selects the
union of matching time windows and the weight can include concurrent work.
Use stack ancestry to distinguish it.

Only complete pairs become intervals. The converter counts unmatched
begins and ends on stderr. It keeps complete children of incomplete
regions. Reader errors, including detected truncation or premature EOF before
physical stream exhaustion, fail before any JSON is written. A trace with no complete selected intervals or explicitly
selected log points also fails.
Aggregate pprof exports lack these boundaries and cannot supply a region clock.

Saved [Go flight recorder](https://pkg.go.dev/runtime/trace#FlightRecorder)
snapshots use the same path. A snapshot can begin or end inside an active
region: incomplete boundaries are reported and excluded, while fully
observed children remain queryable. Separate snapshots may overlap; do not
sum their interval weights as if they were disjoint. The runtime's
`MaxBytes` is a window-size hint, not a guarantee of WriteTo size or
process memory use; the converter independently enforces its input/output
limits. The integration test takes two actual flight-recorder snapshots,
one inside an open parent and one after it ends.

For an end-to-end latency investigation that distinguishes application queue
residence, resource waiting, runnable scheduling and CPU observations, see the
[owned two-request incident](testdata/incident/README.md).
For HTTP client phase attribution, including a successful write callback
followed by a failed buffered write, see the [owned HTTP fixture](testdata/http-client/README.md).

For lifecycle investigations, the independent [goroutine catalog](goroutines/README.md)
records initial status, creation and destruction edges before any derived
lifetime calculation. It does not interpret incomplete lifetimes as leaks.


## Keep selected phase log points

Go's `runtime/trace.Log` records a task ID as well as the goroutine that
emitted the event. These can differ from the currently open region: a
callback can emit a point for task A while running inside task B's region.
Opt in to exactly the category/message pairs that are safe to retain:

```sh
go -C tools/go-trace run . -log-point phase=sent -log-point phase=reply < two.trace > two.json
```

Each match becomes one Chrome thread-scoped instant event (`ph: "i"`,
`s: "t"`) with its exact recorded timestamp, emitting goroutine ID in
`tid`, name equal to the requested pair, category `go.log`, and original
task ID in `args.task_id`. Other log messages are not emitted. Selectors
are literal, case-sensitive, split at the first `=`, with nonempty
category and message; no regex, wildcard or implicit value discovery.
The converter accepts up to 32 distinct selectors, each up to 4096 UTF-8
bytes including the separator. Use only non-sensitive phase labels and
review the output before sharing.

EV Profiler imports these as ordinary zero-weight marks, including marks
from a trace with no complete intervals. Points can extend the recording
extent or add goroutine tracks, so compare by goroutine ID and absolute
timestamp, not track number or relative clock across different exports.
They do not create a sample or change an interval's own elapsed weight.
The raw JSON retains the original task ID; `ev-profiler marks` exposes
valid recorded IDs as decimal text; `ev-profiler marks two.json --go-task 1`
selects one raw ID across tracks but does not pair log points by task. A
task ID is scoped to one recording for queries; background (0) and no-task
(18446744073709551615) IDs are not unique request identities.
Read the raw JSON with a parser that preserves 64-bit integers, not a
floating-point approximation. A missing endpoint or multiple candidates
cannot establish a duration. Do not join
points by their emitting goroutine or infer elapsed time from incomplete
pairs.

To diagnose an intended one-start/one-end operation per task, opt into two
distinct, already explicitly selected endpoints:

```sh
go -C tools/go-trace run . -log-point phase=sent -log-point phase=reply \
  -check-log-pair-start phase=sent -check-log-pair-end phase=reply < two.trace > two.json
```

The checker leaves the JSON unchanged and reports counts on stderr:
complete, start-only, end-only, duplicate, reversed, and unattributed
points. Duplicate endpoints take precedence over reversed order. A
complete pair has one start then one end in observed order with
nondecreasing timestamps; equal timestamps do not establish positive
duration. Missing endpoints may reflect capture boundaries or missing
instrumentation. It does not identify a cause or emit durations.
Background/no-task endpoints are counted separately, never paired.
For each non-complete task class, the checker reports the smallest
observed task ID as a deterministic example; inspect the raw JSON for
other tasks. Both endpoint options are required and each may be specified
once. The optional checker retains state for at most 100,000 distinct
task IDs and refuses a larger check before writing JSON. No pairing
state is retained without these flags.

FlightRecorder snapshots can contain the **same** point. For example, write
snapshot A after `phase=sent`, then B after `phase=reply` on a different
goroutine, before the first point ages out. Convert each file independently
with the same selectors and checker:

```text
A: complete=0, start-only=1
B: complete=1, start-only=0
```

Both contain the identical start point. Combining them as new observations
would duplicate the start. Even an independent process running the same Go
binary can reuse the same numeric task ID. The converter's process ID 1
is a synthetic grouping label, not an OS process identity. A matching
build, task ID or converted PID does not establish cross-file identity.
Retain external capture/process provenance if comparing rolling snapshots;
do not sum overlapping observations or infer an endpoint across files.
The native test exercises the overlapping captures and queries each
import separately.


## Distinguish resource waiting from scheduler waiting

Use `-blocks` to retain complete native Running → Waiting → Runnable
intervals on the waiting goroutine. A synthetic parent frame is named
`Go block: <recorded reason>` (or `Go block` if the reason is absent),
and the nested stack is the target's recorded blocking entry stack.
Reasons such as `chan receive`, `sync`, and `sleep` describe the
recorded waiting state, not necessarily a mutex or I/O call.

```sh
go -C tools/go-trace run . -blocks -wakes -source-lines \
  < tools/go-trace/testdata/blocks/blocks.trace > blocks.json 2> blocks.diag
ev-profiler spans blocks.json --limit 0
ev-profiler spans blocks.json --track all --during 'Go block: chan receive' --limit 0 --json
```

The adjacent `-wakes` interval starts when the same target becomes runnable
and ends when it starts running. Its stack comes from the waking context,
not the blocked target; enabling both options retains these different
non-overlapping intervals on that target instead of skipping the wake
that closes the block. Unmatched entries and observed exits without an observed entry (for
example, a wait already active at the start or a goroutine created
blocked) are reported separately, without fabricating timestamps. A wait
active across the entire capture without either endpoint cannot be
counted as a block interval. A complete interval with no usable
stack retains only the synthetic block frame.

In the saved owned [fixture](testdata/blocks/main.go) native trace parsing
finds 16 complete blocks (14 channel receive, 1 synchronization, 1 sleep),
4 incomplete entries, and one unmatched exit. The channel worker's
own four waiting intervals total 2,304 ns; its recorded stack is
`runtime.chanrecv1` through `main.channelWait`. The mutex worker's
sync block totals 896 ns. Native `go tool trace -pprof=sync` agrees
on these two focused stack totals, but it does not include the sleep
worker's 1,200,960 ns timer wait. `-blocks` is broader than the
native synchronization projection.

```sh
go tool trace -pprof=sync tools/go-trace/testdata/blocks/blocks.trace > sync.pprof
ev-profiler top sync.pprof --track prefix:delay --focus main.channelWait --json
ev-profiler top blocks.json --track 3 --during 'Go block: chan receive' --focus main.channelWait --json
```

For this saved fixture, track 3 is the channel worker (goroutine 9).
Both commands select 2,304 ns. With `--track all`, the same elapsed
query selects 2,816 ns because it also selects overlapping time on
other tracks. Inspect occurrence `range_ns` plus the exact origin
and target track, rather than assuming an occurrence's `weight`
sums only its own elapsed interval. This is not CPU time; different
goroutines can wait simultaneously. The source-line opt-in retains
the blocking target's recorded line, not the waker's line.

The native reader exposes the state transitions and reasons
([pinned reader implementation](https://github.com/golang/exp/blob/e3970619a1a4/trace/event.go)).
The native [sync pprof projection](https://github.com/golang/go/blob/go1.27.1/src/cmd/trace/pprof.go)
selects waiting reasons containing channel, synchronization or select
labels. That projection is aggregate; this converter retains the trace
clock of actual observed entry/exit pairs. The [verifier](testdata/verify_state.py)
compares every complete target interval and blocking stack with native
parsed events, then queries the EV Profiler occurrences. The optional
source-line mode also compares each recorded file/line, and the diagnostics
check accounts for incomplete starts/exits and missing entry stacks.

```sh
python3 tools/go-trace/testdata/verify_state.py \
  tools/go-trace/testdata/blocks/blocks.trace blocks.json \
  --source-lines --diagnostics blocks.diag
```

## Find the region that paid for a syscall

Add `-syscalls` to include time in the Go syscall state, even outside user
regions. After recording `sync.trace` with the
[sync example](https://github.com/cirocosta/ev-profiler/issues/132), run

```sh
go -C tools/go-trace run . -syscalls < sync.trace > sync.json
target/debug/ev-profiler stacks sync.json --track all --depth 1024 --limit 0
target/debug/ev-profiler spans sync.json --track all --during 'Go syscall' --slowest 1
```

Find `syscall.Fsync` in the leaf-first stacks. Follow each stack down past
`Go syscall` to the region on that goroutine. Sum the row's own time once
per stack for each region name. Both `first` calls contribute to `first`.
A concurrent call on another goroutine cannot inherit this region. For
one goroutine, select its track number instead of `all`. Add `--json`
for exact nanoseconds in `stacks.rows[].own`. Text output rounds times.

The interval starts on entry to the syscall state and ends as soon as
the same goroutine leaves it, even if it still has to wait to run. The
entry stack shares that interval. The rest of a region can include other
waits and unobserved operations. It does not measure CPU time.

In older Go 1.11 through 1.21 traces, the reader assigns 1 ns to
instantaneous nonblocking syscall events. Treat this as a placeholder.

Add `-source-lines` to `-syscalls`, `-wakes` or `-blocks` to retain source files
and positive lines actually recorded by Go's trace reader for those stack
frames. EV Profiler preserves the physical sites in `stacks` and
`top --by line`; logical function totals stay aggregated. The state
interval is still elapsed wait time, not sampled CPU time, and a caller's
line may be a call site rather than a function definition. Source paths
can expose private directory names, so this flag is off by default.
Review the resulting JSON before sharing. Missing/invalid locations stay
unknown. The importer trusts this recorded metadata as supplied; it does
not authenticate source paths, verify a build, or inspect source files. The converted trace remains subject to existing byte and model limits.

```sh
go -C tools/go-trace run . -syscalls -source-lines < sync.trace > sync.json
target/debug/ev-profiler top sync.json --track all --by line
```

To isolate directly observed coordinates (rather than combined observed and
symbol-derived locations), use `--by observed-line`. Compare two exports of
the **same** saved trace to check attribution without changing the workload:

```sh
go -C tools/go-trace run . -syscalls < sync.trace > sync-plain.json
go -C tools/go-trace run . -syscalls -source-lines < sync.trace > sync-located.json
target/debug/ev-profiler diff sync-plain.json sync-located.json --track all --sort weight
target/debug/ev-profiler diff sync-plain.json sync-located.json --track all --by observed-line --sort weight
target/debug/ev-profiler top sync-located.json --track all --by observed-line --json
```

In one saved Linux syscall fixture, both exports selected exactly 29,312 ns
of elapsed own weight and the logical function comparison had no changes.
Without source lines all 29,312 ns were unknown; with source lines the
recorded leaf sites were 23,936 ns at `zsyscall_linux_amd64.go:964` and
5,376 ns at line 463. The observed-line diff reports that redistribution,
not a performance change. This is source evidence for the recorded
interval, not CPU utilization or verification of source/build identity.

A goroutine already in a syscall at capture start has no observed entry.
The converter counts unmatched entries and exits on stderr and skips
those calls. It keeps complete calls without an entry stack as
`Go syscall` alone and counts them separately.

## Find a slow wake

After recording `wake.trace` with the
[channel example](https://github.com/cirocosta/ev-profiler/issues/133), run

```sh
go -C tools/go-trace run . -wakes < wake.trace > wake.json
target/debug/ev-profiler spans wake.json --track all --during 'Go wake-to-run'
target/debug/ev-profiler spans wake.json --track all --during main.submit --slowest 1 --json
```

The occurrence's track identifies the target. Its `tid` is the goroutine
ID. The start and end of `range_ns` give the wake and next run times
relative to `recording.origin_ns`. The delay ends when the target starts
running, even if its `consume` region starts later. To see the waking
stack, run `stacks` with the same `--during` and `--slowest` options and
select that track. The `go.wake` frames describe who woke the target.
The converted begin event also has `args.waker_id` when the reader
identifies a waking goroutine.

With `-source-lines`, the source coordinates still belong to the
recorded waking stack, while the track remains the target. In one saved
wake fixture, target goroutine 10 waited 512 ns after waker 1 signaled;
`top --by observed-line` on the target track placed that own elapsed
weight at `chan.go:161` in the waker's stack. This is neither the target's
CPU time nor a count of calls to the source line.

Only `Waiting -> Runnable` starts a wake. The converter pairs it with
`Runnable -> Running` on that target, including the first run of a
goroutine already parked at capture start. Creation, yields, syscall
returns and initial runnable snapshots do not establish a wake. The
converter reports observed wakes still pending at capture end and drops
them. It keeps complete delays without a usable stack and counts them
separately.

In Go 1.26.4 and 1.27.5, `go tool trace -pprof=sched` clips delays to
each goroutine's first run. In the example, the first wake ends at that
instant. The exported `main.submit` total includes only the last two
delays. The converter keeps all three. The scheduler profile can also
include other ways of becoming runnable.

To check for a concurrent write during the example's longest
`main.submit` wake, keep the same name and include all tracks.

```sh
go -C tools/go-trace run . -wakes -syscalls < wake.trace > combined.json
target/debug/ev-profiler top combined.json --track all --during main.submit \
  --slowest 1 --sort total --limit 0
```

Using `--during 'Go wake-to-run'` instead ranks all wakes and can pick a
different interval. To inspect one exact window, read its `range_ns` with
`spans` on `combined.json` and replace `--during` and `--slowest` in `top`
with `--range STARTns..ENDns` using those endpoints. Use the same file
for both queries because adding syscalls can change the recording origin.

A trace writer in a `go.syscall` stack shows overlap with a recorded
syscall. The converter does not reconstruct all running time. Overlap
alone cannot establish what caused the delay.

## Inspect runnable delays beyond wakes

`-runnable` includes `-wakes` and also captures observed transitions from
creation, running/yield/preemption, or syscall return into the runnable state,
ending at the same target's next observed Running transition. Supplying both
flags does not duplicate wakes. The parent labels distinguish
`Go runnable: create`, `Go runnable: syscall return`, and
`Go runnable: <recorded reason>` for Running → Runnable. An absent
running reason remains `Go runnable: running`, not an inferred yield.
The wake subset retains its existing `Go wake-to-run` name.

```sh
go -C tools/go-trace run . -blocks -syscalls -runnable -source-lines \
  < tools/go-trace/testdata/runnable/runnable.trace > runnable.json 2> runnable.diag
ev-profiler spans runnable.json --limit 0
ev-profiler spans runnable.json --track all --during 'Go runnable: syscall return' --json
```

The nested stack belongs to the entry event's **context**, not necessarily
the target's execution. A creation's contextual stack is the creator, while
its separate target stack is available in the
[goroutine lifecycle catalog](goroutines/README.md). A running-to-runnable
entry has the yielding target's stack; a wake has the waking context.
A syscall return may have no usable stack. In that case, keep the synthetic
state frame and report missing evidence, never the earlier syscall entry
stack as if it were observed at return.

The owned [native fixture](testdata/runnable/main.go) explicitly yields,
starts worker goroutines, and blocks a raw pipe read before holding the
sole Go P busy. The saved capture contains 16 complete runnable intervals:

| Entry kind | Count | Total elapsed ns |
| --- | ---: | ---: |
| Creation | 5 | 22,208 |
| Explicit runtime.Gosched | 7 | 29,440 |
| Wake | 3 | 145,728 |
| Syscall return | 1 | 1,977,536 |

These totals sum observed intervals across tracks; concurrent runnable
intervals can overlap, so the sum is not wall time.

The G10 creation interval has 576 ns attributed to the creator's recorded
`main.spawnOnly`, not `main.yieldWorker`. The raw source opt-in metadata
records `./main.go:32` for that contextual frame. On target
G10, its four explicit yields total 14,400 ns. The G11 pipe-reader's
syscall-return runnable interval is 1,977,536 ns with no recorded entry
stack; the earlier syscall interval is separate, not counted twice.

```sh
ev-profiler stacks runnable.json --track 5 --during 'Go runnable: create' --limit 0 --json
ev-profiler top runnable.json --track 5 --during 'Go runnable: runtime.Gosched' --focus main.yieldWorker --json
go tool trace -pprof=sched tools/go-trace/testdata/runnable/runnable.trace > sched.pprof
ev-profiler stacks sched.pprof --track prefix:delay --focus main.yieldWorker --limit 0 --json
```

**Source evidence boundary:** `-source-lines` preserves the recorded
file/line on the new `go.runnable` events in the exported Chrome JSON.
The ordinary EV Profiler importer currently displays their logical
stack names and exact interval costs but does not yet recognize that
new category as physical source-site metadata. The existing block,
syscall and wake categories retain their source sites as before.
[Issue #253](https://github.com/cirocosta/ev-profiler/issues/253)
tracks the separate importer change; rejected variants slowed unrelated
profile imports and were not shipped. An unknown imported coordinate
does not mean the original trace lacks source information.

To inspect the actual creator coordinate without interpreting a path
as a request to open any file:

```sh
python3 - <<'PY'
import json
with open("runnable.json") as f:
    for event in json.load(f)["traceEvents"]:
        if event.get("cat") == "go.runnable" and event.get("name") == "main.spawnOnly":
            print(event["tid"], event["args"])
PY
```

For this fixture that prints target 10 with the file
`./main.go` and line 32. The native verifier below checks the
raw coordinates independently.

In this saved trace, track 5 is G10. The target-local explicit-yield total
agrees with the native pprof `runtime.Gosched` leaf's 14,400 ns.
The native function-focus selection totals 14,976 ns, because a separate
576 ns wake on **G1** has `main.yieldWorker` as the waking context.
It is not G10's creation interval, even though it happens to have the
same duration. Native `-pprof=sched` clips to each goroutine's first **observed** Running
state in these Go versions: the [CLI's goroutine interval selection](https://github.com/golang/go/blob/go1.27.1/src/cmd/trace/pprof.go#L43-L59)
uses the [reader summary's first observed Running timestamp](https://github.com/golang/go/blob/go1.27.1/src/internal/trace/summary.go#L404-L412). Thus its `main.spawnOnly` focus is zero in this
fixture; the converter preserves the actual observed creation-to-first-run
interval. Do not use aggregate focus as a goroutine-identity filter or
infer that the two tools necessarily select the same intervals.

With `-blocks` and `-syscalls`, an observed exit into Runnable ends
the earlier interval and starts the adjacent runnable delay once.
A first runnable status observation has no recorded entry timestamp;
the converter reports a later unmatched run separately. Incomplete
entries at the capture end are discarded. No CPU-time or full running
time reconstruction is implied.

```sh
python3 tools/go-trace/testdata/verify_state.py \
  tools/go-trace/testdata/runnable/runnable.trace runnable.json \
  --kind runnable --source-lines --diagnostics runnable.diag
```

For a larger replay benchmark on an owned Linux capture (not capture
overhead), generate repeated explicit yields:

```sh
out=$(mktemp -d)
go -C tools/go-trace build -trimpath -o "$out/workload" ./testdata/runnable/main.go
"$out/workload" "$out/dense.trace" 80000
EV_GO_RUNNABLE_TRACE="$out/dense.trace" go -C tools/go-trace test . \
  -run '^$' -bench BenchmarkSavedRunnable -benchmem
```

## Inspect recorded stop-the-world ranges

Use `-stw` to retain complete `stop-the-world (...)` ranges from the
Go trace reader. These are the recorded begin/end boundaries, including
non-GC reasons such as starting the trace. Do not equate this measurement
with CPU time or a runtime/metrics pause histogram: the [Go runtime
emits the begin before stopping all processors](https://github.com/golang/go/blob/go1.27.1/src/runtime/proc.go#L1641-L1660)
and the end during resumption. The GC concurrent mark phase, incremental
sweep and mark assist ranges are not included by `-stw` alone.

```sh
go -C tools/go-trace run . -stw < gc.trace > gc.json
ev-profiler summary gc.json
ev-profiler top gc.json --track 1 --json
ev-profiler spans gc.json --track 1 --during "stop-the-world (GC sweep termination)" --slowest 1
```

Use the track named `Go stop-the-world` (track 1 here). Every retained
range spans one synthetic runtime lane (`pid: 1, tid: -1` in Chrome;
the CLI reports no real goroutine ID). The converter checks matching
recorded reason and initiating goroutine at both edges, but does not copy
the range into that goroutine or every other goroutine. It does not
retain the initiating stack. Incomplete boundaries are counted on
stderr and excluded; inconsistent overlapping ranges or mismatched
ends fail conversion. Only complete selected intervals become spans.

One owned native Go 1.27.1 Linux/amd64 trace had three explicit
`runtime.GC()` calls in a region named `allocate-and-collect`.
The exact native trace timestamp differences and EV Profiler
`top --track 1 --json` own weights matched:

| Recorded reason | Ranges | Own elapsed weight (ns) |
| --- | ---: | ---: |
| start trace | 1 | 4,544 |
| GC sweep termination | 3 | 158,464 |
| GC mark termination | 3 | 52,288 |
| Total | 7 | 215,296 |

```sh
ev-profiler top gc.json --track 1 --during allocate-and-collect --json
```

This selected six ranges and 210,752 ns of overlap with the recorded
region; the region itself lasted 1,081,152 ns. Overlap does not establish
that a pause caused a particular request delay. Do not sum the STW and
goroutine tracks as if they were disjoint process time or count the
global pause once per goroutine. Adding the opt-in lane can change the
recording origin, track numbers and default selected track. Compare
the same lane and capture conditions.

## Inspect the recorded global GC concurrent mark phase

Use `-gc-mark` to retain complete `GC concurrent mark phase` ranges
reported by the Go trace reader. Their scope is global (`ResourceNone`),
not the goroutine or processor that happens to emit a boundary. See
[Go's reader range mapping](https://github.com/golang/go/blob/go1.27.1/src/internal/trace/event.go).
A begin and end may be emitted in different goroutines. This measures
elapsed time between the reader's recorded boundaries, **not** GC CPU
time, the duration of an entire collection, or a stop-the-world pause.
It does not identify an allocation or show that a collection caused a
particular request delay.

```sh
go -C tools/go-trace run . -gc-mark -stw -gc-assists < gc.trace > gc.json
ev-profiler summary gc.json
ev-profiler spans gc.json --track 1 --during "GC concurrent mark phase" --json
ev-profiler top gc.json --track 1 --json
```

Select the track called `Go GC concurrent mark` (track 1 here).
It uses one synthetic negative track ID, not a real goroutine
(`pid: 1, tid: -9223372036854775808` in Chrome; no real `tid`
in EV Profiler). It stays distinct from the STW and mark-assist lanes;
when both flags are used an otherwise representable assist actor that
collides with the reserved ID is rejected rather than silently merged.

For the owned three-collection trace above, the exact native begin/end
differences were 382,016 ns, 177,152 ns and 258,624 ns, and EV Profiler
reported 817,792 ns on the global mark lane. The separate STW lane
retained its original 215,296 ns; these and any concurrent assists or
application regions can overlap and must not be summed as disjoint CPU
or pause time. A second saved allocation-heavy Go 1.27.1 trace contained
95 complete concurrent-mark ranges totaling 21,948,928 ns, independently
matched against the native Go trace parser.

A snapshot can begin during an ongoing phase: `RangeActive` does not
establish its starting timestamp. Skip incomplete ranges and report
their unmatched edges and observed active-without-begin events on stderr; inconsistent overlapping begins or
reversed ends fail conversion rather than fabricate a duration. Equal
boundaries have zero elapsed time; no synthetic positive duration is added.
Overlapping FlightRecorder snapshots can retain the same phase twice.
In two owned overlapping snapshots the identical 446,592 ns phase
appeared in both; those are duplicate observations, not two GC phases.
Compare a known non-overlapping recording window instead.

## Inspect elapsed GC mark assist by goroutine

A goroutine allocating memory can help the concurrent garbage collector
mark reachable objects. Use `-gc-assists` to retain the trace reader's
complete `GC mark assist` ranges, separately from the app's regions and
the global STW lane. Go's [runtime mark-assist trace events](https://github.com/golang/go/blob/go1.27.1/src/runtime/traceruntime.go#L403-L410)
mark elapsed boundaries; the goroutine can also be
[parked waiting for work](https://github.com/golang/go/blob/go1.27.1/src/runtime/mgcmark.go#L822).
The elapsed interval is not assist CPU time or a count of allocations.

```sh
go -C tools/go-trace run . -stw -gc-assists < assist.trace > assist.json
ev-profiler summary assist.json
ev-profiler top assist.json --track 2 --json
ev-profiler spans assist.json --track 2 --during "GC mark assist" --slowest 1
```

Complete assists for each actor appear on a separately named
`Go GC mark assist (goroutine N)` lane. Its raw Chrome `tid` is
`-N-2` (the importer presents no real thread ID for synthetic lanes);
the label preserves the actor ID. This mapping is checked for signed
integer overflow and is disjoint from nonnegative goroutine IDs and the
STW lane at -1. Select the named lane from
`summary`, not a fixed track number; the default selection can change.
The converter does not copy the initiating stack or infer an allocation site.

Only a matching observed begin and end on the same actor form an
interval. A reader's `RangeActive` event is a snapshot of an existing
range, not its true start; it does not replace an observed begin.
Incomplete beginnings/ends and active events without an observed begin
are counted separately on stderr (counts of observed events, not
necessarily distinct missing ranges). Overlapping begins on one actor
or reversed boundaries fail. Concurrent assists on different actors
are valid and can overlap. The synthetic lanes share the existing
track/span/output limits.

An owned Go 1.27.1 Linux/amd64 workload used two goroutines allocating into
bounded rings, with an isolated `GOGC=25` setting. Native trace parsing and
EV Profiler on one saved capture had exact matching counts and weights:

| Actor/category | Ranges | Elapsed weight (ns) |
| --- | ---: | ---: |
| Assist, goroutine 21 | 412 | 16,072,128 |
| Assist, goroutine 20 | 469 | 18,163,264 |
| All recorded assists (sum) | 881 | 34,235,392 |
| All recorded STW | 191 | 1,924,792 |

The process-wide `/cpu/classes/gc/mark/assist:cpu-seconds` metric changed
by 19,368,303 ns of CPU time over that experiment. It is a different
measurement, not expected to match the per-actor elapsed sum. The fixture
is not a production tuning recommendation. Query one actor lane and
compare an exact `range_ns` from the same recording to a relevant user
region; neither overlap nor a long assist alone establishes what caused
a request's tail latency. Do not sum overlapping lanes or overlapping
flight-recorder captures as independent process time. Two actual rolling
Go 1.27.1 snapshots of a bounded allocation workload contained 446 and
879 complete assist ranges respectively. All 446 first-snapshot
(actor, begin, end) tuples also appeared in the second; independently
converted weights were 17,326,335 ns and 34,994,558 ns. These are
overlapping recordings, not 1,325 new observations.

### Relate mark, assist and pause ranges without double-counting elapsed time

Convert one saved trace with `-gc-mark -gc-assists -stw`, then select the
same global mark windows for each lane using `top --track N --during
"GC concurrent mark phase" --json`. A lane's selected elapsed weight is
clipped to those windows; it is not exclusive wall time. On the
two-goroutine allocation trace above, the results matched an independent
integer-time intersection of the native Go range boundaries:

| Lane | Whole recording (ns) | Inside mark windows (ns) |
| --- | ---: | ---: |
| Global concurrent mark phase | 21,948,928 | 21,948,928 |
| Assist, goroutine 21 | 16,072,128 | 14,560,832 |
| Assist, goroutine 20 | 18,163,264 | 16,204,288 |
| STW | 1,924,792 | 1,732,216 |

The **sum** of the two assist lanes inside the mark windows is 30,765,120 ns,
greater than the 21,948,928 ns of global mark elapsed time. Only
19,322,304 ns is covered by at least one recorded assist interval;
11,442,816 ns is covered by both. These are elapsed overlaps, not a
measurement of simultaneous CPU execution. Even for the two global
lanes, summing mark plus STW gives 23,873,720 ns, but their unique
combined time is 22,141,504 ns because their intersection is 1,732,216 ns.

To calculate the unique assist coverage using the converted trace alone,
export each set of occurrences and use its exact relative `range_ns`
boundaries, not the `weight` of an all-track query:

```sh
go -C tools/go-trace run . -gc-mark -gc-assists -stw < assist.trace > assist.json
ev-profiler spans assist.json --track all --during 'GC concurrent mark phase' --limit 0 --json > mark.json
ev-profiler spans assist.json --track all --during 'GC mark assist' --limit 0 --json > assists.json
```

For example, the first mark occurrence in this capture has
`range_ns: [179136, 443136]` (264,000 ns). Its row's `weight` is
264,000 on the mark lane alone but 1,138,112 with `--track all`,
because that query aggregates selected elapsed samples from multiple
lanes. It is not a longer phase. The integer endpoints remain the same.

```python
import json
from collections import defaultdict

def ranges(name):
    obj = json.load(open(name))
    rows = obj["occurrences"]["rows"]
    assert len(rows) == obj["occurrences"]["total"]
    return rows

def union(xs):
    merged = []
    for lo, hi in sorted(xs):
        if merged and lo <= merged[-1][1]:
            merged[-1] = (merged[-1][0], max(merged[-1][1], hi))
        else:
            merged.append((lo, hi))
    return merged

def duration(xs):
    return sum(b - a for a, b in xs)

def intersect(xs, ys):
    i = j = 0
    while i < len(xs) and j < len(ys):
        a, b = xs[i]
        c, d = ys[j]
        if max(a, c) < min(b, d):
            yield max(a, c), min(b, d)
        if b <= d:
            i += 1
        else:
            j += 1

mark = union(row["range_ns"] for row in ranges("mark.json"))
actors = defaultdict(list)
for row in ranges("assists.json"):
    actors[row["track"]].append(row["range_ns"])
clips = [piece for xs in actors.values() for piece in intersect(union(xs), mark)]
print("mark elapsed", duration(mark))
print("assist sum inside mark", duration(clips))
print("mark elapsed covered by >=1 assist", duration(union(clips)))
print("excess overlap multiplicity", duration(clips) - duration(union(clips)))
```

The script runs on the two JSON results above (same recording and time
origin). With two actor lanes, the excess overlap multiplicity equals
their overlap duration. With more actor lanes that difference is an
extra-incidence total, not necessarily the unique time with multiple
active assists. None of these calculations attributes latency to the
garbage collector or replaces measured CPU, queue or application
timing.

## Use Go's aggregate pprof projections when a clock is not needed

The [Go trace command](https://go.dev/src/cmd/trace/doc.go) can also
project a saved trace into an aggregate pprof recording:

```sh
go tool trace -pprof=syscall sync.trace > sync-syscall.pprof
target/debug/ev-profiler top sync-syscall.pprof --by observed-line --json
target/debug/ev-profiler top sync-syscall.pprof --track 1 --json

go tool trace -pprof=sched wake.trace > wake-sched.pprof
go tool trace -pprof=sync wake.trace > wake-sync.pprof
target/debug/ev-profiler top wake-sched.pprof --by observed-line --json
target/debug/ev-profiler top wake-sync.pprof --by observed-line --json
```

The native [projection implementation](https://go.dev/src/cmd/trace/pprof.go)
sums elapsed state intervals by stack. Its
[profile writer](https://go.dev/src/internal/trace/traceviewer/pprof.go)
uses the same `contentions/count` and `delay/nanoseconds` tracks for
`syscall`, `sched`, `sync` and `net`. Track 1 measures the event count;
the default last track measures accumulated elapsed time. A single
sample message can represent many events. The generic `trace/count`
period does not identify the chosen projection or establish statistical
sampling, CPU time, or a sample clock. Keep the projection kind with
the saved filename or capture notes. Compare like projection kinds and
capture conditions, not just identically named tracks.

A saved Linux Go 1.27.1 synthetic syscall fixture and a separate wake
fixture demonstrate the distinction (these are measured elapsed event
weights, not an optimization benchmark):

| Saved trace and selection | Event occurrences | Own delay (ns) |
| --- | ---: | ---: |
| Syscall: native `-pprof=syscall` | 60 | 29,312 |
| Same syscall trace: converter `-syscalls` | 60 | 29,312 |
| Wake: native `-pprof=sched` | 90 | 37,440 |
| Same wake trace: converter `-wakes` | 60 | 14,912 |
| Same wake trace: native `-pprof=sync` | 60 | 25,472 |

The syscall projections agree on both leaves (23,936 ns at
`zsyscall_linux_amd64.go:964` and 5,376 ns at line 463).
In the wake fixture, the native scheduler profile includes 22,528 ns
of additional runnable-state intervals; the converter specifically
selects wake-to-run pairs, excluding creation and yields. The sync
projection measures blocking time rather than runnable queue delay.
Boundary handling can also differ. These examples are not a promise of
identity for every saved trace.

The [scheduler histogram example](../../docs/go.md#scheduler-latency-histogram-samples-versus-stack-attributed-events)
compares native scheduler projections with the process-wide sampled
runtime/metrics histogram; the two counts need not agree.

Use aggregate pprof for a compact stack breakdown. Use the converter
when you need the goroutine track, timestamps, a region overlap, or the
individual wake/syscall occurrence. A native projection with no sample
messages currently fails EV Profiler import as having no usable data;
it is not a declared zero goroutine-leak snapshot.

## Limits and tests

Input and buffered output are each limited to 256 MiB. This is an encoded-byte limit, not a process heap cap (slab capacity, range tables and the trace reader also consume memory). The converter
allows up to 8,192 goroutine tracks, 2,000,000 starts and a depth of
1,024. Pending intervals and each stack frame count toward these limits.
A selected log point occupies one record; starts reserve two records
for their edges, and at most 4,000,000 total are allowed.
The [Chrome and model limits](../../docs/formats.md#limits)
also apply when loading the result. Check names, stacks and task IDs before
sharing a converted trace.

Run `make check-go-trace` from the repository root to build the CLI,
run Go vet and exercise the converter and queries. This check is separate
from `make check` so Rust users need no Go installation.

For a local conversion benchmark (100 and 100,000 regions, real trace
generation outside the measured loop):

```sh
go -C tools/go-trace test -run '^$' -bench '^BenchmarkConvertRegions$' -benchmem -count=5
```

A fresh runtime trace varies between invocations. For rigorous before/after
performance testing, retain one capture and convert that exact payload in
both builds, and collect CPU/heap profiles separately from timing.
