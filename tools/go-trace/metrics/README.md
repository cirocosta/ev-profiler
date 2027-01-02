# Inspect recorded Go runtime metric points

The pinned Go execution-trace reader exposes a small set of
[unsigned metric observations](https://go.dev/src/internal/trace/event.go)
separately from intervals and CPU stacks. Use this optional catalog
to inspect them in saved traces from applications you control, for
example when investigating an allocation-heavy region or GC phase.
The normal elapsed-interval and CPU-sample converters are unchanged.
These are gauge observations, not stack weights; this JSON is not a
Chrome trace or an input for EV Profiler's stack queries.

From the repository root:

```sh
go -C tools/go-trace run ./metrics < assist.trace > metrics.json
go -C tools/go-trace run ./metrics -metric /gc/heap/goal:bytes < assist.trace > goal.json
```

The three metric names from the pinned reader are:

| Name | Meaning and boundary |
| --- | --- |
| `/memory/classes/heap/objects:bytes` | The trace reader labels the GC pacer live-heap estimate, not a fresh runtime/metrics heap-object gauge. |
| `/gc/heap/goal:bytes` | Recorded GC heap goal, or a zero sentinel when heap-based triggering is disabled; not a hard process-memory limit. |
| `/sched/gomaxprocs:threads` | Recorded setting for Go execution concurrency, not the number of busy threads or sampled CPU utilization. |

### The producer matters more than the shared metric label

The Go 1.27.1 [trace reader](https://github.com/golang/go/blob/go1.27.1/src/internal/trace/event.go)
names `EvHeapAlloc` as `/memory/classes/heap/objects:bytes`. But the
[runtime pacer](https://github.com/golang/go/blob/go1.27.1/src/runtime/mgcpacer.go)
emits its `heapLive` estimate when it changes and resets it to
the marked byte count at GC mark termination. It excludes newly
unmarked garbage after marking, even before it is swept, and can
include unused slots in newly acquired spans. The similarly named
[runtime/metrics gauge](https://github.com/golang/go/blob/go1.27.1/src/runtime/metrics.go)
instead reads `heapStats.inObjects`, which includes objects not yet
freed. Neither is process RSS or cumulative allocation traffic.
The producer has the same distinction in [Go 1.26.4](https://github.com/golang/go/blob/go1.26.4/src/runtime/mgcpacer.go).
Do not subtract a drop in the trace gauge from the
[recorded sweep counters](../sweeps/README.md) as if both measure the
same accounting or time window. A drop alone does not prove sweeping
has finished or memory has been released to the operating system.
The original trace label and exact value are preserved.

The [trace heap-goal emitter](https://github.com/golang/go/blob/go1.27.1/src/runtime/traceruntime.go)
writes zero if the calculated heap goal is unlimited or GOGC is
negative. This is a producer sentinel, not a missing observation,
a zero-byte allocation limit, or evidence that GC never ran. An
explicit collection can still run, as can GC driven by a memory limit
with GOGC disabled (see [runtime/debug.SetGCPercent](https://pkg.go.dev/runtime/debug#SetGCPercent)).

A disposable Go 1.27.1 workload disables ordinary GOGC triggering,
sets a very large memory limit, and explicitly calls `runtime.GC()`:
```sh
go -C tools/go-trace build -o /tmp/go-goal-off ./metrics/testdata/goal-off
/tmp/go-goal-off > /tmp/goal-off.trace
go -C tools/go-trace run ./metrics -metric /gc/heap/goal:bytes < /tmp/goal-off.trace
go -C tools/go-trace run . -gc-mark -stw < /tmp/goal-off.trace > /tmp/goal-off.json
ev-profiler spans /tmp/goal-off.json --track all --during "GC concurrent mark phase" --json
```

In one native trace, both goal observations were exactly zero, at
11527341149182400 and 11527341149468160 ns. EV Profiler returned a
complete mark interval at relative [6208, 284352] ns, with recorded
origin 11527341149182272 ns: the interval lasted 278144 ns. A zero
trace goal therefore does not imply zero GC activity. In the same
recording, the heap-object trace value fell from 2,864,136 to 2,657,800
bytes at 11527341149465984 ns, within the recorded GC mark-termination
range. The source shows this is the pacer reset; these two observations
do not measure sweep reclamation. This is a toy forced-collection
example, not a claim about automatic collection frequency or service
performance.

### Reading the catalog

See also the [Go runtime metrics definitions](https://pkg.go.dev/runtime/metrics)
for the separately sampled API, not as a substitute for tracing
producer semantics.
The catalog preserves the reader's name and value, not a fresh runtime
metrics sample. Observations can be repeated, irregularly spaced and
interleaved. Overlapping FlightRecorder snapshots may retain the same observations; they are not independent points. Missing observations are unknown. No inferred time series,
interpolation, smoothing, rescaling, period conversion or per-goroutine
attribution is applied. An event's contextual goroutine is not the
owner of the process-wide gauge.

The JSON object has `schema: 1` and a `points` array in reader order.
Each point contains `trace_time_ns` (signed decimal string on the
reader's trace clock), `name`, and `value` (unsigned decimal string).
Strings retain exact integers in JSON clients. Keep the trace time
source alongside a catalog; these are not Unix timestamps. A
selection with no recorded points is an empty array, not an observed
zero gauge. The optional `-metric` name must match one of the exact
three names; the default retains all three.

One owned Go 1.27.1 allocation-heavy trace from the GC-mark and assist
examples contained exactly 13,501 native points: 13,213 heap-object,
96 heap-goal and 192 concurrency observations. Direct native
`go tool trace -d=parsed` output matched every timestamp, name and
value, including duplicate observations. For example, one exact
recorded point is:

```json
{"trace_time_ns":"11485054194351232","name":"/gc/heap/goal:bytes","value":"3596448"}
```

To relate observations to an elapsed span, convert the **same** trace
with `go -C tools/go-trace run . -gc-mark -stw < assist.trace > elapsed.json`
and query `ev-profiler summary elapsed.json --json`. Subtract that export's
exact string `recording.origin_ns` from a metric's `trace_time_ns` using
integer arithmetic. For example, when the export origin is
11,485,054,194,351,104 ns, the above goal observation is at relative
128 ns. The concurrency observation at
11,485,054,194,350,848 ns is at relative −256 ns, before the chosen
elapsed export's origin; do not move it into the interval or invent a
measurement at zero. Preserve the original catalog; selecting other
lanes can change the elapsed export's origin. Matching timestamps from
one recording permits temporal comparison only, not proof an observed
heap change caused a pause or latency.

## Limits and validation

The command reads and validates the pinned native reader to physical
EOF before publishing buffered JSON, with 256 MiB input, 1,000,000
selected points and 128 MiB encoded-output caps. These are encoded-data
and item limits, not hard process heap limits. An exceeded limit or
reader/verifier error produces no partial catalog. A successful read
does not prove the source capture is complete; see the
[upstream reader limitation](https://github.com/cirocosta/ev-profiler/issues/225).
The converter does not open binaries, resolve symbols, or capture an
external process.

Tests use the owned saved Go CPU and FlightRecorder fixtures, exact
native reader comparisons, decimal integer extremes, filter parity,
byte/point boundaries and premature EOF controls:

```sh
go -C tools/go-trace test ./metrics
go -C tools/go-trace test ./metrics -run '^$' -bench 'BenchmarkPoint' -benchmem
```

The fixed-schema point encoder uses a reusable scratch buffer,
allowlisted names and integer append formatting instead of allocating
a struct and marshaling each row. A local Go 1.27.1 Linux/amd64
point-only benchmark measured median 30.14 ns/op, 0 B/op and 0 allocs/op
versus 424.8 ns/op, 240 B/op and 5 allocs/op for the tested
`encoding/json.Marshal` reference. These are isolated encoder timings,
not trace-reader throughput or whole-command allocation counts.


### Benchmark the saved-trace catalog

Generate one owned dense fixture and reuse those exact bytes across builds:

```sh
out=$(mktemp -d)
go -C tools/go-trace build -o "$out/workload" ./metrics/testdata/dense
"$out/workload" > "$out/dense.trace"
EV_GO_METRIC_TRACE="$out/dense.trace" go -C tools/go-trace test ./metrics \
  -run '^$' -bench BenchmarkNativeMetricCatalog -benchmem -count 5
EV_GO_METRIC_TRACE="$out/dense.trace" go -C tools/go-trace test ./metrics \
  -run TestNativeDenseMetricLimits -v
EV_GO_METRIC_TRACE="$out/dense.trace" go -C tools/go-trace test ./metrics \
  -run '^$' -bench 'BenchmarkNativeMetricCatalog/all$' \
  -o "$out/metrics.test" -cpuprofile "$out/cpu.pprof" -memprofile "$out/mem.pprof"
ev-profiler top "$out/cpu.pprof"
ev-profiler top "$out/mem.pprof" --track prefix:alloc_space
```

This benchmark reads the trace once and discards output instead of retaining
another JSON copy in the test harness. Encoded bytes are still checked against
the catalog limit during replay. The exporter retains bounded typed points
until native input validation completes, then emits the identical JSON using
a reusable bounded output buffer. The encoded-byte cap is not a hard cap on
the trace reader's memory or process RSS; measure those separately.
