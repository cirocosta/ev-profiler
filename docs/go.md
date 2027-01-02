# Profiling Go applications

Use EV Profiler to query saved Go profiles and compare captures. For live
services, collect only from applications you control, using an authorized
diagnostics interface or the application's own instrumentation. Keep captures
private: stack names, source paths and labels can contain sensitive information.

## Choose the measurement

| Question | Go profile | EV Profiler track |
| --- | --- | --- |
| What consumes CPU? | CPU | `prefix:cpu` |
| What allocates memory? | heap or allocs | `prefix:alloc_space` or `prefix:alloc_objects` |
| What stays live? | heap or allocs | `prefix:inuse_space` or `prefix:inuse_objects` |
| Where do goroutines block? | block | `prefix:delay` |
| Which critical sections cause contention? | mutex | `prefix:delay` |
| Where are goroutines parked now? | goroutine | inspect the track with `summary` |

Use an explicit track, not just the filename. Heap and allocs contain
both live and cumulative allocation measurements; their default selections
differ. Live-memory profiles reflect published GC-related accounting, not instantaneous live allocations (see the capture example below).
Mutex delay is attributed to the holder's stack at the end of a critical
section; block delay is attributed to the blocked stack. Both represent
sampled cumulative waiting, not elapsed time on a wall clock. Waiting by
several goroutines can exceed elapsed time. See [runtime/pprof](https://pkg.go.dev/runtime/pprof)
for the sampling controls and semantics.

For example, use the shipped profiles from the repository root:

```sh
profiles=crates/import/tests/fixtures/pprof
ev-profiler top "$profiles/allocs.pprof" --track prefix:alloc_space
ev-profiler top "$profiles/allocs.pprof" --track prefix:inuse_space
ev-profiler callers "$profiles/mutex.pprof" --track prefix:delay --function sync
```

A pprof file is untimed aggregate data. Neither a duration nor a sampling
period makes it an event timeline. See [recording metadata](json.md#recording-and-track-metadata)
for exact recorded Unix capture time, duration and period; never multiply CPU weights by their
sampling period again. [pprof merge](https://github.com/google/pprof/blob/main/profile/merge.go) combines capture headers. With known timestamps it keeps the earliest; missing timestamps can change or erase the result. Use an external capture sequence rather than inferring an interval from that timestamp. Compare full retained-heap snapshots rather than merging them to calculate growth.

## Diagnose lock contention without confusing the observer with the workload

Use both profiles from the checked-in [contention workload](../crates/import/tests/fixtures/pprof/workload/main.go).
The same four worker goroutines acquire a mutex, sleep while holding it and
release it. The block profile describes where the waiters blocked; the
mutex profile attributes approximate cumulative waiting to the releasing
stack. They have the same track names, not the same semantics.

```sh
profiles=crates/import/tests/fixtures/pprof
ev-profiler stacks "$profiles/block.pprof" --track prefix:delay --limit 0
ev-profiler stacks "$profiles/mutex.pprof" --track prefix:delay --limit 0
```

These saved native Go profiles report the following exact recorded delay weights
(`--json` exposes integer nanoseconds, and recorded source lines appear in
`stacks`):

| Profile | Leaf and caller | Own delay (ns) |
| --- | --- | ---: |
| block | `runtime.chanrecv1` ← `runtime/pprof.StopCPUProfile` | 88,106,585 |
| block | `sync.(*Mutex).Lock` ← `main.contend.func1` at line 60 | 38,254,885 |
| block | `sync.(*WaitGroup).Wait` ← `main.contend` at line 66 | 21,790,666 |
| mutex | `sync.(*Mutex).Unlock` ← `main.contend.func1` at line 62 | 38,324,111 |

The largest single block-profile stack here is the profiler stopping the
CPU capture, not the worker locking a mutex. It represents 59.47% of the
148,157,470 ns block total. That follows from the workload calling
`StopCPUProfile` while block profiling is enabled. The
[Go implementation](https://github.com/golang/go/blob/go1.27.1/src/runtime/pprof/pprof.go#L947-L957)
waits for the CPU profile writer to finish. Inspect actual caller stacks
before acting on a high-ranking synchronization primitive; where possible,
collect contention and CPU profiles in separate matched runs.

To isolate the worker stacks in these specific saved profiles:

```sh
ev-profiler top "$profiles/block.pprof" --track prefix:delay --focus main.contend.func1 --json
ev-profiler top "$profiles/mutex.pprof" --track prefix:delay --focus main.contend.func1 --json
ev-profiler top "$profiles/block.pprof" --track prefix:contentions --focus main.contend.func1 --json
ev-profiler top "$profiles/mutex.pprof" --track prefix:contentions --focus main.contend.func1 --json
```

The focused delay weights are 38,254,885 and 38,324,111 ns respectively;
both focused count tracks report 775. Each selected count is represented
by one aggregate stack, not 775 separate rows. `--focus` matches a substring
in the stack and changes the selected denominator; it does not identify a
mutex instance, pair a waiter with a holder, or establish contention for
an individual lock acquisition. The small difference between these two
recorded weights is not a speed change. Do not add the profiles' delays or
compare their percentages as if they measured disjoint work. For before/after
measurements, compare like profile kinds with matched sampling settings.

In particular, record the actual settings separately from the file.
Go's [binary block and mutex profile writer](https://github.com/golang/go/blob/go1.27.1/src/runtime/pprof/pprof.go#L461-L467)
writes the same `contentions/count` period of 1 regardless of the block
sampling rate or mutex sampling fraction. An owned Go 1.27.1 Linux fixture
of four workers contending for a mutex confirmed identical period metadata
under both of these deliberately different settings:

| SetBlockProfileRate (ns) | SetMutexProfileFraction | Recorded period in both files |
| ---: | ---: | --- |
| 1 | 1 | 1 count of contentions |
| 1,000,000 | 10 | 1 count of contentions |

An identical header is not evidence that every event was sampled or that
two profiles used the same rates. The block and mutex profiles also have
the same period type and sample types, so preserve the profile kind with
the original capture. EV Profiler retains the producer's header without
inferring a sampling rate or rescaling the recorded weights.

### Continuous mutex waiting is not a mutex profile

For a long-running process, the cumulative runtime metric
[`/sync/mutex/wait/total:seconds`](https://pkg.go.dev/runtime/metrics)
is a continuous signal of process-wide contention, including
`sync.Mutex`, `sync.RWMutex`, and runtime-internal locks. It is approximate,
not an exact event ledger. Subtract snapshots within the same process and
divide by elapsed wall time for an approximate waiting-seconds-per-second
rate. Several goroutines may wait simultaneously, so a rate above one is
possible. It is not CPU utilization.

The metric does not require mutex pprof to be enabled. In Go 1.27.1,
the [scheduler samples goroutine state transitions](https://github.com/golang/go/blob/go1.27.1/src/runtime/proc.go#L1334-L1373)
and weights measured mutex waiting by its tracking period (8).
The [runtime also samples internal lock waiting](https://github.com/golang/go/blob/go1.27.1/src/runtime/mprof.go#L650-L665);
the [metric adds those cumulative counters](https://github.com/golang/go/blob/go1.27.1/src/runtime/debug.go#L167-L178).
Mutex pprof has a separate
[sampling fraction](https://github.com/golang/go/blob/go1.27.1/src/runtime/mprof.go#L812-L838)
and attributes application mutex waiting to the releasing stack; runtime
internal contention may have unresolved attribution (for example,
`runtime._LostContendedRuntimeLock`). Its recorded totals already
include the producer's sampling weights: do not multiply by the profile
fraction or by eight. The metric and the profile need not match even
when both observe the same workload.

The owned [mutex metric workload](../crates/import/tests/fixtures/pprof/mutex-metric-workload/main.go)
uses eight workers on two Go Ps. Each worker takes a shared mutex 100
times and sleeps briefly inside the critical section. Run separate
fresh processes at each fraction, rather than changing the profile
fraction halfway through a cumulative profile. Build the [raw companion](cli.md#inspect-raw-signed-pprof-measurements)
and ordinary CLI first:

```sh
fixture=crates/import/tests/fixtures/pprof/mutex-metric-workload
out=$(mktemp -d)
go build -trimpath -o "$out/workload" "$fixture/main.go"
for fraction in 0 1 10; do
  "$out/workload" "$out/mutex-$fraction.pprof" "$fraction" > "$out/mutex-$fraction.stats"
  python3 "$fixture/verify.py" "$out/mutex-$fraction.pprof" "$out/mutex-$fraction.stats" \
    --ev-profiler target/release/ev-profiler --weights target/release/ev-profiler-pprof-weights
done
```

One native Go 1.27.1 Linux/amd64 run per setting:

| Mutex pprof fraction | Metric delta (waiting seconds) | Elapsed (seconds) | Recorded worker count | Recorded worker delay (ns) |
| ---: | ---: | ---: | ---: | ---: |
| 0 (disabled) | 6.299034024 | 0.930886975 | 0 | 0 |
| 1 | 6.433171048 | 0.917129707 | 799 | 6,373,821,642 |
| 10 | 6.332073024 | 0.922577315 | 760 | 6,097,218,926 |

The verifier compares native raw pprof's exact count and delay to the
raw companion and, for enabled captures, the worker's releasing stack
in the ordinary EV Profiler. At fraction zero, the raw profile has no
sample messages despite the nonzero continuous metric. At fraction
10, the recorded count is a weighted profile estimate, not a count of
individual sample messages or acquisitions. All three metric values are
process-wide estimates. The focused profile values are not; neither is
ground truth for the other. These independent captures are not a
benchmark of profiling overhead.

For continuous monitoring, chart the counter's interval rate, record
process identity/start time to avoid subtracting across restarts, discard
negative/reset intervals, and collect a separate suitably scoped mutex
profile to investigate elevated waiting. The metric sums multiple atomic
counters, not a simultaneous transactional snapshot; its read cost is
not measured by this fixture. Keep raw captures and sampling settings.
Do not make a monitoring threshold depend on exact agreement with pprof
or infer a lock identity from the metric.

### A sample-free contention capture

A block or mutex snapshot can contain no sample messages at all. Use the
native pprof raw report to distinguish a valid declaration with no recorded
stack rows from a failed capture or an unsupported file:

```sh
profiles=crates/import/tests/fixtures/pprof
go tool pprof -symbolize=none -raw "$profiles/contention-idle-mutex.pprof"
go tool pprof -symbolize=none -raw "$profiles/contention-disabled-mutex.pprof"
```

For both saved profiles the report lists `contentions/count` and
`delay/nanoseconds`, but no samples. The checked-in fixture recorded 79
contentions and 250,412,942 ns delay in a separate enabled contended run.
The enabled idle run and the **disabled** contended run both have no sample
messages despite different settings and work. These are raw profile
observations, not a performance comparison. An empty interval delta can
also reflect canceling nonzero endpoints. Zero recorded weight is not
proof of zero real waiting or that the collector ran.

The ordinary stack importer refuses these sample-free two-track profiles
(`no samples, intervals or marks that can be used`), so a function-level
`diff` cannot compare them with a positive recording. For a whole-recording
comparison, build the [optional raw measurement companion](cli.md#inspect-raw-signed-pprof-measurements)
separately and inspect each endpoint:

```sh
weights=target/release/ev-profiler-pprof-weights
for mode in idle disabled contended; do
  for kind in block mutex; do
    "$weights" "$profiles/contention-$mode-$kind.pprof" --json
  done
done
```

The six saved profiles give the following exact recorded net weights:

| Capture | Block count | Block delay (ns) | Mutex count | Mutex delay (ns) |
| --- | ---: | ---: | ---: | ---: |
| Enabled, idle | 0 | 0 | 0 | 0 |
| Disabled, contended | 0 | 0 | 0 | 0 |
| Enabled, contended | 80 | 337,420,023 | 79 | 250,412,942 |

For each zero endpoint, `sample_messages` is zero and the declared rows
remain present. For the positive endpoint, query its actual recorded
stack costs with the normal profiler:

```sh
ev-profiler top "$profiles/contention-contended-mutex.pprof" --track prefix:delay
```

This provides recorded totals plus the positive endpoint's stacks, not a
function-level before/after diff. Compare only like-for-like captures;
these demonstration runs intentionally differ in workload or sampling
configuration. Preserve the original files and actual capture mode,
sampling settings and profile kind. Do not synthesize samples to make a
comparison succeed. See [issue #216](https://github.com/cirocosta/ev-profiler/issues/216)
for the deferred function-level improvement and performance gate.

## Scheduler latency: histogram samples versus stack-attributed events

For a long-running Go service, the cumulative
[`/sched/latencies:seconds` histogram](https://pkg.go.dev/runtime/metrics)
is useful for tracking the distribution of observed runnable time without
keeping a full execution trace. It is process-wide, has no stack or
goroutine identity, and its bucket counts are **not** an exact count of
runnable-to-running intervals.

Go 1.26.4 and 1.27.1 use a tracking period of eight eligible per-goroutine
departures from the running or syscall state. The
[Go 1.27.1 scheduler](https://github.com/golang/go/blob/go1.27.1/src/runtime/proc.go)
starts tracking on a sampled departure (excluding direct running/syscall
interchange), accumulates runnable time and records the observation on
entry to running. A new goroutine can also start tracked;
[the period](https://github.com/golang/go/blob/go1.27.1/src/runtime/runtime2.go)
is an implementation detail, not one sample per eight arbitrary runnable
events (also see the [Go 1.26.4 definition](https://github.com/golang/go/blob/go1.26.4/src/runtime/runtime2.go)). The [metric implementation](https://github.com/golang/go/blob/go1.27.1/src/runtime/metrics.go)
exports the histogram's recorded counts directly, rather than multiplying
them by the sampling period.

By contrast, Go's native `trace -pprof=sched` projects completed,
positive-duration runnable intervals in its selected time scope into
aggregate stack weights. The [projection](https://github.com/golang/go/blob/go1.27.1/src/cmd/trace/pprof.go)
attributes the interval to its entry stack; the generic
`contentions/count` track is not necessarily lock contention.

Use this [owned fixture](../crates/import/tests/fixtures/pprof/scheduler-histogram-workload/main.go)
to compare both from the same process. With one Go P and an explicit
80,000 calls to `runtime.Gosched`, it reads the cumulative histogram
immediately before and after the loop, during a saved trace:

```sh
fixture=crates/import/tests/fixtures/pprof/scheduler-histogram-workload
out=$(mktemp -d)
go build -trimpath -o "$out/workload" "$fixture/main.go"
GOGC=off GOMEMLIMIT=off "$out/workload" "$out/schedule.trace" > "$out/stats.txt"
go tool trace -pprof=sched "$out/schedule.trace" > "$out/schedule.pprof"
ev-profiler top "$out/schedule.pprof" --track prefix:contentions --focus main.yieldLoop
ev-profiler top "$out/schedule.pprof" --track prefix:delay --focus main.yieldLoop --by observed-line
python3 "$fixture/verify.py" "$out/schedule.pprof" "$out/stats.txt"
```

The command disables ordinary GC and its memory limit **only for the
short-lived synthetic workload**, to reduce unrelated background activity.
It is not a production profiling recommendation. Twenty native Linux/amd64
runs (ten per Go version) gave:

| Producer | Process-wide histogram count delta | Native and EV Profiler count at `runtime.Gosched` under `main.yieldLoop` |
| --- | ---: | ---: |
| Go 1.26.4 | 10,001–10,004 | 80,000 each |
| Go 1.27.1 | 10,001–10,003 | 80,000 each |

In one Go 1.27.1 capture, the matching native profile row had 80,000
events and 12,681,728 ns of accumulated runnable delay at the recorded
`runtime/proc.go:403` site; the process-wide histogram increased from
2 to 10,005 observations. EV Profiler agreed on both focused weights.
This difference is expected from the producer's tracking policy and
process-wide scope. It is not an exact ratio that can be used to
reconstruct stack attribution, elapsed wall time or CPU utilization.

For a continuous dashboard, retain the histogram bucket edges and
copy the counts before reusing a metrics sample. Difference the
cumulative count in each bucket between observations of the **same
process**, build and bucket layout; do not difference across restarts,
changed layouts or decreasing counters. If the total delta is zero, no
new histogram observation was recorded, not necessarily no waiting.
A percentile of the delta gives a bucket-bounded latency estimate, not
a precise individual duration. Individual bucket loads are not a synchronized
global snapshot. Use the histogram to identify trends, then collect a
bounded owned trace and query the appropriate native stack projection
when you need attribution. Do not multiply all histogram counts by
eight to claim exact event totals. See the
[trace projection guide](../tools/go-trace/README.md#use-gos-aggregate-pprof-projections-when-a-clock-is-not-needed)
for the difference between a native scheduler projection and EV
Profiler's narrower wake-to-run intervals.

## Benchmark and profile separately

[Go's benchmark tools](https://go.googlesource.com/perf/) cover statistical
comparison of repeated test measurements. On matched revisions, use the
same workload, toolchain, machine and settings, collecting several independent
runs (at least ten per arm is [benchstat's recommendation](https://go.googlesource.com/perf/+/HEAD/cmd/benchstat/main.go)).
Compare ns/op, B/op and allocs/op with benchstat. Use a separate matched
profile run to find the functions responsible; capturing each allocation or
recording blocking events can perturb performance. See [Go diagnostics](https://go.dev/doc/diagnostics).

## Two snapshots: retained memory versus allocation churn

Run the following small example in a disposable directory. It retains
two buffers, captures a profile, retains eight more, and captures again.
The forced GC and exact memory sampling are for this laboratory example,
not defaults for a production service.

```go
package main

import (
    "os"
    "runtime"
    "runtime/pprof"
)

var held [][]byte

//go:noinline
func retain(n int) {
    for i := 0; i < n; i++ {
        held = append(held, make([]byte, 64<<10))
    }
}

func snapshot(path string) {
    runtime.GC()
    f, err := os.Create(path)
    if err != nil { panic(err) }
    if err := pprof.Lookup("heap").WriteTo(f, 0); err != nil { panic(err) }
    if err := f.Close(); err != nil { panic(err) }
}

func main() {
    runtime.MemProfileRate = 1
    retain(2)
    snapshot("before.pprof")
    retain(8)
    snapshot("after.pprof")
    runtime.KeepAlive(held)
}
```

Save as `snapshots.go`. Build with `go build -trimpath -o snapshots snapshots.go`
and run `./snapshots` in that directory. Compare the full, nonnegative profiles:

```sh
ev-profiler diff before.pprof after.pprof --track prefix:inuse_space --sort weight --limit 1
ev-profiler diff before.pprof after.pprof --track prefix:alloc_space --sort weight --limit 2
```

Example from Go 1.27.1 linux/amd64, excerpted from the two real queries:

```text
inuse_space:
      before       after       change     share  function
  128.05 KiB  640.38 KiB  +512.33 KiB  +12.26pp  main.retain  snapshots

alloc_space:
      before       after       change     share  function
  128.07 KiB  640.73 KiB  +512.66 KiB  -40.74pp  main.retain  snapshots
           -  320.00 KiB  +320.00 KiB  +20.47pp  compress/flate.(*fastGen).addBlock  snapshots  (new)
```

Exact values may vary with the runtime. In this run the earlier profile's
own compression work appears in cumulative allocations. Although
`main.retain`'s allocation share decreased, its absolute allocation grew.
Use `--sort weight` to rank absolute weight changes (growth or shrinkage),
`--sort share` for the change in mix, and `--json` for exact integers.
A retained-heap comparison identifies allocating functions whose live weight
changed. Use `top --by line` separately on each snapshot to inspect recorded
source sites. Neither establishes why an object is still reachable, nor
accounts for memory outside the Go heap.

### A capture can lag even before the first collection

Go's memory profiles are published in GC-related accounting cycles, not
an instantaneous heap inventory. In particular, the
[runtime.MemProfile contract](https://pkg.go.dev/runtime#MemProfile)
allows up to two cycles of lag. The
[runtime implementation](https://go.dev/src/runtime/mprof.go)
accumulates pending events when the active profile is entirely empty
(to support runs initially without GC), but that fallback does not
necessarily apply to every later capture before the first collection.

The [owned fixture](../crates/import/tests/fixtures/pprof/heap-publication-workload/main.go)
allocates and retains 512 KiB, captures a heap profile, retains another
1 MiB, and captures again without GC. It then explicitly collects,
clears both references and collects again. The disabled automatic GC
and exact sampling rate are for this short laboratory process only;
do not apply these settings to a long-running service just to profile it.

```sh
out=$(mktemp -d)
go build -trimpath -o "$out/workload" \
  crates/import/tests/fixtures/pprof/heap-publication-workload/main.go
(cd "$out" && GOGC=off GOMEMLIMIT=off ./workload > stats.txt)
for stage in first second postgc1 postgc2 released_before_gc released_gc1 released_gc2; do
  ev-profiler top "$out/$stage.pprof" --track prefix:inuse_space --limit 0 --json
  ev-profiler top "$out/$stage.pprof" --track prefix:alloc_space --limit 0 --json
done
# Optional deterministic cross-check with native Go and EV Profiler:
python3 crates/import/tests/fixtures/pprof/heap-publication-workload/verify.py "$out"
```

Here are the **own** recorded byte weights for the two allocation sites
(not the whole runtime heap). The GC counters are read immediately before
each capture. Ten independent runs on each of Go 1.26.4 and Go 1.27.1
(Linux/amd64) produced the same focused weights and GC counters:

| Capture | Completed GC cycles | Early in-use | Later in-use | Early cumulative | Later cumulative |
| --- | ---: | ---: | ---: | ---: | ---: |
| First, early retained | 0 | 524,288 | 0 | 524,288 | 0 |
| Second, both retained | 0 | 524,288 | **0** | 524,288 | **0** |
| Post-GC 1 | 1 | 524,288 | 1,048,576 | 524,288 | 1,048,576 |
| Post-GC 2 | 2 | 524,288 | 1,048,576 | 524,288 | 1,048,576 |
| References cleared, before GC | 2 | 524,288 | 1,048,576 | 524,288 | 1,048,576 |
| Released, GC 1 | 3 | 0 | 0 | 524,288 | 1,048,576 |
| Released, GC 2 | 4 | 0 | 0 | 524,288 | 1,048,576 |

Both functions have a native one-object allocation after publication.
In the first capture the later-site row is absent (not yet allocated);
in the second it is present in the native `go tool pprof -symbolize=none -raw`
output with values `[0, 0, 0, 0]` (alloc_objects, alloc_space, inuse_objects,
inuse_space). The ordinary importer correctly omits it from positive-weight
results. Zero recorded weight does not prove no allocation. Go 1.27.1
also records numeric label `bytes:[1048576]` on that zero row. The raw
numeric-label catalog can retain evidence of that zero-weight size class:

```sh
ev-profiler pprof-num-labels "$out/second.pprof" \
  --label-key bytes --sample-type alloc_space --limit 0 --json
# Go 1.27.1 excerpt: {"value":"1048576","messages":1,"weight":0}
```

Go 1.26.4 instead omits the size label on that zero row. Its
[heap writer](https://github.com/golang/go/blob/go1.26.4/src/runtime/pprof/protomem.go)
only derives block size from published nonzero allocation totals; the
[Go 1.27.1 writer](https://github.com/golang/go/blob/go1.27.1/src/runtime/pprof/protomem.go)
uses the record's explicit `ObjectSize`. The size-class query has no
1 MiB row on the 1.26.4 second capture in this fixture, even though the
underlying native zero sample row is present. This is a producer change,
not a regression in the label reader. The optional verifier compares the
actual native size-class label rows with EV Profiler and allows
`--zero-size-class present` for 1.27.1 or `absent` for 1.26.4.

A size class is not an allocation-site filter or count of allocated
objects: the native location and sample rows establish the site in
this fixture. A numeric label alone does not turn an unpublished
zero measurement into one allocated megabyte.

```mermaid
flowchart LR
    A[Allocate and keep 512 KiB] --> B[First capture: 512 KiB published]
    B --> C[Allocate and keep another 1 MiB]
    C --> D[Second capture: still 512 KiB recorded]
    D --> E[GC and sweep publication]
    E --> F[Both captured: 1.5 MiB]
    F --> G[Clear references; capture still 1.5 MiB]
    G --> H[GC and sweep]
    H --> I[In-use zero; cumulative 1.5 MiB]
```

For example, the process's `runtime.ReadMemStats.HeapAlloc` increased
from 822,624 bytes before the first capture to 2,780,600 bytes before the
second in one of the Go 1.27.1 runs, even while the two focused pprof
weights remained unchanged. `HeapAlloc` includes other runtime and
profiling allocations (and objects not yet swept), so do not use its
process-wide difference as a particular site's allocation count.

To compare retained memory across versions or over time, record GC
state and capture mode, use matched full snapshots and inspect the
actual profile weights. Forcing GC changes application behavior; it is
appropriate in controlled runs that explicitly measure post-GC retention,
not an automatic prescription for production. These observations
explain a potential misleading flat or stale series; they do not show
that the importer lost samples or that memory was leaked.


## Distinguish workloads inside one CPU profile

Go's `runtime/pprof.Do` labels the goroutine executing the function and
new goroutines created within that call. A pre-existing worker does not
inherit labels from the goroutine enqueueing its next job. Attach the
labels where the work actually runs, not just where the work is submitted.

For a dedicated worker with a known unlabelled base context:

```go
base := context.Background()
pprof.SetGoroutineLabels(base) // clear any inherited worker labels
for job := range jobs {
    if job.phase == "" {
        work(job)
        continue
    }
    pprof.Do(base, pprof.Labels("phase", job.phase), func(context.Context) {
        work(job)
    })
}
```

Here `pprof.Do` restores the labels of its **argument context** on return;
the worker explicitly initializes its base labels, and the base context
deliberately has no labels so they do not leak into the
worker's next unlabelled job. If using a per-job context for cancellation
or deadlines, retain those semantics separately and ensure the worker's
base labels are restored after the job. Avoid putting request identifiers
or other private, high-cardinality values in labels.

Use Go's tag report to verify what the recording actually contains, then
isolate or compare phases with EV Profiler:

```sh
go tool pprof -tags worker.pprof
ev-profiler top worker.pprof --pprof-keep-label phase=parse
ev-profiler diff worker.pprof worker.pprof --before-pprof-keep-label phase=parse --pprof-keep-label phase=render --sort weight
```

An experiment with a worker started before any labelled jobs ran five jobs
of about 400 ms each: parse, render, unlabelled, parse, unlabelled. Go 1.27.1
on Linux/amd64 recorded the following CPU weights, independently checked with
`go tool pprof -top -sample_index=cpu -unit=nanoseconds -tagfocus='phase=^parse$'`
(and the corresponding render predicate):

| Where labels were applied | Total recorded CPU | parse | render | Without either label |
| --- | ---: | ---: | ---: | ---: |
| Producer only | 2.00 s | No match | No match | 2.00 s |
| Inside the worker | 2.00 s | 800 ms | 400 ms | 800 ms |

EV Profiler refused the unmatched producer-only filters rather than
returning an empty success. Both tools agreed on the selected weights in
the worker-labelled capture. Exact measurements can vary on another run.

The two jobs with `parse` used twice the total recorded CPU of the one
`render` job here; that does not imply higher CPU cost per operation.
Count operations independently when comparing workload efficiency.
A selected profile's percentages use its selected weight as denominator;
Go pprof's tag report displays shares of the original capture.

Go CPU profiling can record profiling-buffer overflow as a weighted
`runtime/pprof.lostProfileEvent` row with no workload labels (see the
[Go runtime overflow record](https://github.com/golang/go/blob/go1.27.1/src/runtime/profbuf.go#L315-L331)
and [pprof encoder](https://github.com/golang/go/blob/go1.27.1/src/runtime/pprof/proto.go#L328-L338)).
A label-filtered selection can therefore exclude this evidence of loss.
Inspect the original, unfiltered CPU profile separately:

```sh
ev-profiler top worker.pprof --track prefix:samples --focus runtime/pprof.lostProfileEvent --sort own --limit 0
```

The focus matches substrings; inspect the exact marker row and its own
sample count. An empty selection means no matching retained stacks, not
proof the capture was complete. Do not attribute lost samples to a
particular workload label or use them to rescale the selected weight:
the missing stacks and labels are unknown.

### Independent label dimensions

A single label selects a marginal, not the intersection of two labels.
In one Go 1.27.1 goroutine snapshot, 26 labelled goroutines shared the
same parked stack but carried two independent labels. Two other
unlabelled goroutines were parked on a separate stack, and the snapshot
also contained the capturing goroutine (29 goroutines in total):

| Parked stack | lane=a | lane=b | Total |
| --- | ---: | ---: | ---: |
| phase=parse | 3 | 5 | 8 |
| phase=render | 7 | 11 | 18 |
| Total labelled | 10 | 16 | 26 |

Go records both labels when they are applied to the executing goroutine.
In this fixture a nested `pprof.Do` replaced the earlier lane label
without changing the phase. EV Profiler's single-label selections
reported the marginal totals 8, 18, 10 and 16 respectively.

For the exact fixed fixture labels, Go's pprof tool can first export
the joint cell, without symbolizing against a local binary:

```sh
go tool pprof -symbolize=none -tagfocus='^phase:parse$,^lane:a$' -proto multi.pprof > parse-a.pprof
ev-profiler top parse-a.pprof --json
```

The exported profile contained exactly three goroutines. The tagfocus
argument uses Go pprof's regex syntax; this example is specific to the
literal fixture keys and values, not a general expression for arbitrary
label text. Preserve the original profile and record the external
projection predicate separately: EV Profiler reads the resulting
aggregate, not the external filter or an original-capture denominator.

### Isolating recorded allocation sizes

Go allocation/heap profiles record `bytes` as a numeric label for the
allocation size. An exact raw size is not the same as dividing sampled
bytes by sampled objects: estimated weights can differ due to scaling.
Discover the exact available sizes directly from the recorded numeric labels:

```sh
ev-profiler pprof-num-labels allocs.pprof --label-key bytes --sample-type alloc_space --limit 3
```

The checked-in native fixture has 29 raw size classes, 39 sample messages
and 202,702,020 allocated bytes. The three heaviest classes have raw sizes
3,203,072 (192,184,320 bytes), 4,096 (8,158,037 bytes) and 1,048,576
(1,048,576 bytes). Each class's selected weight is independent of the
raw size. Selecting `inuse_space` lists the same 29 recorded values even
though only eight have positive selected weight. This inventories one
numeric key and measurement without resolving stack references.

Use the raw, explicitly numeric size label to compare cost at one size:

```sh
ev-profiler top allocs.pprof --pprof-keep-num-label bytes=4096
ev-profiler top allocs.pprof --track prefix:inuse_space --pprof-keep-num-label bytes=4096
```

The checked-in Go runtime allocation fixture records 1,991 estimated
allocated objects and 8,158,037 allocated bytes in the raw size 4,096
class, of which 1,990 estimated objects and 8,151,558 bytes remain in use.
The unfiltered aggregate has 3,866 allocated objects and 202,702,020
allocated bytes. The size predicate isolates the class without rescaling
any measurement or treating one profile message as one allocation.
It matches explicitly encoded unitless numeric labels only, not string
labels or labels whose producer supplied a nonempty unit.
Neither is an elapsed per-job timeline.

**Recorded size is not necessarily requested size.** In the Go allocator,
a byte slice can occupy a rounded size class. The
[Go 1.27 allocator](https://github.com/golang/go/blob/go1.27.1/src/runtime/malloc.go)
passes the allocated size to its heap profiler, and the
[heap writer](https://github.com/golang/go/blob/go1.27.1/src/runtime/pprof/protomem.go)
records the object size as the numeric label.

The [owned size fixture](../crates/import/tests/fixtures/pprof/heap-size-workload/main.go)
keeps eight dynamically sized byte slices alive, allocating them through the
same non-inlined function and call site. The following native Go 1.26.4
and 1.27.1 Linux/amd64 captures, with MemProfileRate=1 and two explicit GCs,
had exactly one recorded allocation stack and five labeled size classes
at `main.allocate`:

| Requested slice lengths (bytes) | Recorded size label | Objects | Recorded bytes |
| --- | ---: | ---: | ---: |
| 33, 35, 33 | 48 | 3 | 144 |
| 63 | 64 | 1 | 64 |
| 65, 65 | 80 | 2 | 160 |
| 1023 | 1024 | 1 | 1024 |
| 1025 | 1152 | 1 | 1152 |
| **2342 requested bytes** | | **8** | **2544** |

Reproduce the example (the verifier expects the tested Linux/amd64
allocator classes; other architectures or Go versions may differ):

```sh
fixture=crates/import/tests/fixtures/pprof/heap-size-workload
out=$(mktemp -d)
go build -trimpath -o "$out/workload" "$fixture/main.go"
GOGC=off GOMEMLIMIT=off GOMAXPROCS=2 "$out/workload" "$out/heap.pprof"
ev-profiler top "$out/heap.pprof" --track prefix:alloc_space --focus main.allocate
ev-profiler top "$out/heap.pprof" --track prefix:alloc_space --focus main.allocate \
  --pprof-keep-num-label bytes=48
python3 "$fixture/verify.py" "$out/heap.pprof"
```

The unfiltered function has 2544 own allocated bytes; selecting size 48
leaves exactly 144 own bytes (three objects, one sample message). The
numeric-label inventory by itself is whole-file, so unrelated allocations
can also contribute to class 48. Combine an exact label selection with
a stack query to isolate the example. The 202-byte difference is not
total process overhead, and the recorded class cannot tell a caller
whether it requested 33 or 35 bytes. The verifier independently compares
all four recorded measurements and every class with native raw pprof.

When comparing heap or allocation profiles, keep the sampling rate consistent.
Go records its memory profile rate as a `space/bytes` period and already
scales sampled measurements to estimate unsampled allocations. A differing
recorded period can imply different sampling density or uncertainty, not a
change in measured workload cost. EV Profiler's text and Markdown comparisons disclose a differing period
when the retained valid type and unit match; JSON retains both headers. It never rescales the weights again.
Equal reported periods do not establish comparable capture conditions;
merged pprof profiles may report the maximum period from their inputs.

### Why matching the process is not enough when the memory profile rate changes

Set `runtime.MemProfileRate` once, early in application startup. The
[Go runtime contract](https://pkg.go.dev/runtime#MemProfileRate) assumes
a constant rate over the process lifetime. Go's
[heap profile writer](https://github.com/golang/go/blob/go1.27.1/src/runtime/pprof/pprof.go)
passes the current rate when serializing existing sampled allocation
records; the [scaling implementation](https://github.com/golang/go/blob/go1.27.1/src/runtime/pprof/protomem.go)
uses it for both the cumulative allocation and in-use estimates. Changing
the rate later can therefore change the weight of an old sampled bucket,
not merely how frequently future allocations are collected.

The [disposable control](../crates/import/tests/fixtures/pprof/rate-reweight-workload/main.go)
intentionally violates that contract **only in a scratch process**. It
keeps one 1,024-byte object at an isolated non-inlined allocation site,
checks the raw `runtime.MemProfile` bucket before and after each capture,
and does no new work at that site. Run from the repository root with Go
and EV Profiler available:

```sh
src="$PWD/crates/import/tests/fixtures/pprof/rate-reweight-workload/main.go"
scratch=$(mktemp -d)
(
  cd "$scratch"
  go build -trimpath -o control "$src"
  ./control
  for file in original changed restored; do
    go tool pprof -symbolize=none -focus=main.retainExactlyOne -raw "$file.pprof"
    for track in alloc_objects alloc_space inuse_objects inuse_space; do
      ev-profiler top "$file.pprof" --focus main.retainExactlyOne --track "prefix:$track" --json
    done
    ev-profiler-pprof-weights "$file.pprof" --json
  done
)
```

Twenty independent local Go 1.27.1 runs gave the same focused values:

| Capture | Declared period (space/bytes) | Raw sampled alloc/in-use (objects/bytes, each) | Emitted alloc/in-use (objects/bytes, each) |
| --- | ---: | ---: | ---: |
| Original | 1 | 1 / 1,024 | 1 / 1,024 |
| Changed | 4,096 | 1 / 1,024 | 4 / 4,629 |
| Restored | 1 | 1 / 1,024 | 1 / 1,024 |

The raw focused bucket remained unchanged before and after all 60
captures, and Go pprof's raw four-track rows matched EV Profiler's four
selected weights (240 comparisons). The companion reported each file's
declared period; its **whole-recording** totals are not the focused values
in the table. Other runtime and serialization allocations are not
controlled. This example demonstrates an apparent change of 3,605 live
bytes with no corresponding new sampled object at the tested site,
not a memory leak, a profiler bug, or a recommendation to modify a live
service. The emitted object and byte estimates are truncated separately to signed integers.
Do not compensate by scaling the pprof weights again or try to infer the
original allocation-time rate from the header; preserve the actual
capture settings and compare like-for-like processes with fixed rates.

## Longer-running applications

Keep a bounded series of periodic full snapshots and short CPU recordings,
with process identity, build identity, capture time, duration and sampling
settings recorded alongside them. Confirm comparable conditions before
subtracting cumulative measurements across captures; process restarts
reset these measurements. For memory growth, compare live snapshots. For
rare latency events, use Go's [flight recorder](https://go.dev/blog/flight-recorder)
to keep a limited recent execution-trace window, then use the
[Go trace converter](../tools/go-trace/README.md) to query named regions,
syscalls, resource-blocked intervals, runnable delays (including wake-to-run) and recorded GC intervals (stop-the-world
and mark assist) from saved traces. For request-local HTTP latency, see the
[HTTP phase fixture](../tools/go-trace/testdata/http-client/README.md), which
distinguishes local admission, write callbacks and response consumption. For a trace co-captured with CPU
profiling, the optional [Go trace sample exporter](../tools/go-trace/samples/README.md)
retains timestamped CPU stack observations as count points on the original
trace clock. This is separate from elapsed intervals and pprof aggregate
weights. To compare known co-captures, the optional
[Go trace clock anchor catalog](../tools/go-trace/clocks/README.md)
reports the recorded trace, monotonic and wall-clock anchors separately;
it does not automatically align recordings or promise wall-clock precision.
For goroutine churn or suspected leaks, the optional [lifecycle catalog](../tools/go-trace/goroutines/README.md)
separates first status observations from actual create/destroy endpoints.
It complements live-goroutine gauges and pprof snapshots without treating
a missing endpoint as a leak.
The flight recorder is a Go runtime feature; EV Profiler does
not maintain a continuous capture service.
Set independent limits on capture frequency, file size and retained disk
usage. Choose those limits with measured overhead on your own application.

Go's [HTTP pprof](https://pkg.go.dev/net/http/pprof) also exposes interval
delta profiles for several profile types. A signed delta may include
negative sample values. EV Profiler currently skips negatives with a note;
do not treat such an import as a complete signed change. Even an empty
`goroutineleak/count` delta can mean unchanged nonzero detections, not zero
detected leaks: an owned Go 1.27.1 capture had full snapshots of 2 before
and after an empty interval delta. Keep capture mode with the original
recording. Prefer two full snapshots and EV Profiler's `diff` until signed
inputs are supported.

For HTTP heap capture, do not assume `heap?seconds=1&gc=1` forces a GC
at either endpoint. In the Go 1.27.1
[handler](https://go.dev/src/net/http/pprof/pprof.go), the interval
branch is selected before the standalone `gc` argument is examined.
Three local, in-process handler runs per mode reported forced-GC counter
increments of 0 (plain heap), 1 (standalone `gc=1`), and 0 (combined
`seconds=1&gc=1`). When deliberately measuring post-GC retained memory,
use two separately acquired full snapshots with matched GC settings;
forcing GC also perturbs the workload. The interval metadata comes from
the producer's wall-time readings, not a guaranteed monotonic or GC
boundary.

### A signed heap delta can reverse the apparent conclusion

The bundled [signed-heap workload](../crates/import/tests/fixtures/pprof/signed-heap-workload/main.go)
keeps a 512 KiB allocation at one source site, then releases it and
keeps 256 KiB at a different site. Two full native Go 1.27.1 heap
snapshots record those changes. The Go tool creates a signed profile
by subtracting the first snapshot from the second:

```sh
profiles=crates/import/tests/fixtures/pprof
go tool pprof -symbolize=none -sample_index=inuse_space -top "$profiles/signed-heap-delta.pprof"
ev-profiler top "$profiles/signed-heap-delta.pprof" --track prefix:inuse_space --focus main.hold --json
```

| Allocation site | Native signed live-byte delta | EV Profiler import of signed delta |
| --- | ---: | ---: |
| `main.holdFirst` | −524,288 | discarded |
| `main.holdSecond` | +262,144 | +262,144 |

The native profile also records −1 and +1 live objects respectively.
EV Profiler's note says it skipped two negative values: one in
`inuse_objects` and one in `inuse_space`. The note is about the
imported profile, not only the selected track. The positive retained
weight alone is **not** net growth. These two sites actually shed
256 KiB with no net change in object count.

If only the signed interval recording remains, inspect all its raw
measurement totals without constructing a stack profile:

```sh
ev-profiler-pprof-weights "$profiles/signed-heap-delta.pprof" --json
```

For `inuse_space` in this **entire** recording, the positive total is
270,704 bytes, negative magnitude is 524,288 bytes, and signed net is
−253,584 bytes. The difference from the focused −256 KiB workload
change is other runtime/profiler allocations. This inventory does not
identify which functions released memory or establish a capture mode;
it reports the signed values actually recorded. The four empty
contention profiles from the earlier example also report zero input
Sample messages and zero raw totals here, without implying no waiting.

The same inventory reports advisory capture headers. In the checked-in
native fixtures, the signed delta and first full snapshot have the same
recorded Unix time, `1798829177314296881` ns; the second full snapshot
records `1798829177316477559` ns. A separate CPU profile records duration
`2028542791` ns, while these heap snapshots omit duration. Do not sort
merged or delta profiles into a chronology from these values alone; keep
actual capture mode, schedule and run identity alongside saved files.

The raw inventory also reports the advisory period tuple without
rescaling the weights. For example, checked-in native CPU, allocation,
sample-free block and signed heap delta profiles report respectively
10,000,000 nanoseconds of CPU, 4,096 bytes of space, one contentions/count
and one space/bytes. The [pprof format](https://github.com/google/pprof/blob/main/proto/README.md)
treats this as informational; Go's [heap writer](https://go.dev/src/runtime/pprof/protomem.go)
already estimates allocation values. Go's block and mutex writers both
report period one even when their runtime sampling controls differ.
Do not infer sampling settings or absence of activity from these
declarations.

To inspect both directions by function reliably, query the full snapshots:

```sh
ev-profiler diff "$profiles/signed-heap-before.pprof" "$profiles/signed-heap-after.pprof" \
  --track prefix:inuse_space --focus main.hold --sort weight --json
```

The focused selection has 524,288 bytes before and 262,144 after.
The diff reports `main.holdFirst` as gone (524,288 → 0) and
`main.holdSecond` as new (0 → 262,144). The same comparison on
`prefix:inuse_objects` reports the respective −1/+1 change even
though both selection totals equal one. The example focuses the two
workload functions, not all runtime allocations. A full-snapshot
difference measures changes in recorded retained allocations; it
does not explain why objects remain reachable or measure process RSS.
Use `alloc_space` for cumulative allocation activity, not live memory.

## Symbols and source context

Go's runtime normally produces names and source locations itself, including
for many stripped Go binaries. The missing-symbol case is different.
[pprof's symbolization](https://github.com/google/pprof/blob/main/doc/README.md)
and [Go's embedded symbol/line tables](https://pkg.go.dev/debug/gosym) are
better starting points than a full decompiler. Keep the exact program binary
and any debug information from the build. A Go toolchain build ID and an ELF
GNU build ID are not necessarily the same identifier; compare the type of
identity recorded by the profiler. Use original capture metadata where
available, and do not assign names from an unmatched binary. EV Profiler
does not automatically open binaries or fetch symbol information.

### Record the executable identity and build configuration separately

On Linux, Go's runtime pprof writer obtains the executable mapping's
**GNU ELF build ID**, not the Go toolchain's build ID. See
[the runtime ELF note parser](https://go.dev/src/runtime/pprof/elf.go)
and [mapping producer](https://go.dev/src/runtime/pprof/proto.go).
The GNU note may be absent even when the binary still has a Go build ID.
EV Profiler preserves that missing mapping identity as unknown. It neither
reads the binary nor reconstructs an identity from a function name.

Use the [owned co-capture fixture](../tools/go-trace/samples/testdata/correlate/main.go)
to exercise the distinction. From the repository root, on a Linux Go
toolchain with `readelf` and the built EV Profiler on PATH:

```sh
out=$(mktemp -d)
pkg=./samples/testdata/correlate
mkdir -p "$out"/{normal,no-note,stripped,debug}
go -C tools/go-trace build -trimpath -buildvcs=false -o "$out/normal/probe" "$pkg"
go -C tools/go-trace build -trimpath -buildvcs=false -ldflags='-B none' -o "$out/no-note/probe" "$pkg"
go -C tools/go-trace build -trimpath -buildvcs=false -ldflags='-s -w' -o "$out/stripped/probe" "$pkg"
go -C tools/go-trace build -trimpath -buildvcs=false -gcflags='-N -l' -o "$out/debug/probe" "$pkg"
for variant in normal no-note stripped debug; do
  (cd "$out/$variant" && ./probe)
  go version -m "$out/$variant/probe"
  go tool buildid "$out/$variant/probe"
  readelf -n "$out/$variant/probe"
  readelf -SW "$out/$variant/probe"
  sha256sum "$out/$variant/probe"
  go tool pprof -symbolize=none -raw "$out/$variant/cpu.pprof"
  ev-profiler summary "$out/$variant/cpu.pprof" --json
done
```

These builds use the same source; flags are laboratory controls rather
than production recommendations. In the actual Linux/amd64 Go 1.27.1
experiment, the identities recorded in the saved pprof mappings match
the GNU notes byte-for-byte. All four have a Go build ID; all four
binaries have different SHA-256 digests. The ID values below are from
this particular build, not golden values for future toolchains.

| Build | GNU note / recorded pprof ID for `probe` | File bytes |
| --- | --- | ---: |
| Normal | `91ce5923e1b143fb8317da28e31583f219d9086a` | 2,979,604 |
| No GNU note | absent / null | 2,979,585 |
| Stripped | `020be61bf23156e43a64e637dc5375e89b07d3b1` | 1,941,664 |
| Package debug | `dcf2d89c643fafa97e67f54a19975121af1cc903` | 2,979,429 |

The normal binary's `go tool buildid` instead reports
`ZJ7TmvfS_Vlg1S6dzo_S/pYJ5oPFyfBJGYAT05te1/jPsdnq4UNjeNrF-hw5uw/n4oQcIV77TDzpXqeO4dR`.
Do not compare these different identifier namespaces.

An important reproducibility trap: `go version -m` prints the **same**
module and build settings for normal, no-note and stripped variants
(excluding the first line that contains the executable pathname). This
is expected: Go's [build-info generation](https://go.dev/src/cmd/go/internal/load/pkg.go)
omits linker flags when `-trimpath` is set, because linker flags can contain
system paths. The debug variant does record `-gcflags="-N -l"`.
Equal printed build info is not proof of identical binaries. Preserve
the actual build recipe and the compiled artifact.

```sh
ev-profiler diff "$out/normal/cpu.pprof" "$out/stripped/cpu.pprof" --json
ev-profiler diff "$out/normal/cpu.pprof" "$out/no-note/cpu.pprof" --json
```

On these captures, `diff.recorded_identity_context.shared_basenames`
lists `probe` as having a different reported identity for normal vs.
stripped, with two unresolved system mappings. Normal vs. no-note has
three unresolved shared basenames and no different reported identities.
Unresolved is not equal; the advisory catalog does not change logical
function matching. All four native CPU captures still have observed
source-line evidence, including the stripped build with no ELF `.symtab`
or `.debug_line` but a retained `.gopclntab`. Embedded Go metadata can
preserve attribution without conventional debug sections. The measured
weights varied across independent executions; this is an attribution
experiment, not a performance comparison.

When saving a profile for later investigation, keep these facts together:

```mermaid
flowchart LR
    P[Saved owned profile] --> M[Recorded mapping identity]
    B[Exact built artifact] --> G[GNU build ID]
    B --> H[Executable SHA-256]
    B --> I[Go build ID and build info]
    R[Build recipe and source revision] --> B
    M --> C[Compare same identity namespace]
    G --> C
    H --> V[Verify retained artifact bytes]
    C --> Q[Attribution confidence]
    V --> Q
```

Save the actual compiler version, flags (avoid recording secrets), source
revision, artifact digest and capture settings alongside the profile.
Use the digest to confirm the later artifact is exactly the one you saved.
Build identifiers and module names are advisory corroboration, not a
replacement for that provenance. Do not substitute a different binary
because a symbol spelling, printed module version or source path matches.
Only inspect artifacts you built or are authorized to inspect.
