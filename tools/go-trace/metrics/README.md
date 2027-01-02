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
| `/memory/classes/heap/objects:bytes` | Recorded heap-object bytes; includes memory of dead objects not yet marked free, not process RSS or cumulative allocation volume. |
| `/gc/heap/goal:bytes` | Recorded GC heap goal, a target for the end of a GC cycle, not a measurement of current retained memory or a hard process-memory limit. |
| `/sched/gomaxprocs:threads` | Recorded setting for Go execution concurrency, not the number of busy threads or sampled CPU utilization. |

See the [Go runtime metrics definitions](https://pkg.go.dev/runtime/metrics).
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

