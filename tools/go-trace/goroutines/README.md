# Inspect recorded goroutine lifecycle edges

For a long-running Go service, a growing live-goroutine gauge can indicate
churn, backlog, or retained workers. A goroutine pprof snapshot tells
where goroutines are parked at capture time; it does not provide their
birth or death times. A saved Go execution trace preserves a different
kind of evidence: recorded state transitions for individual goroutines.

This opt-in catalog retains three kinds of native reader observations:

- `observed`: `Undetermined` to a known state. The reader first learns
  about this goroutine; there is **no recorded creation** in this row.
  The observation can arrive well after the trace's beginning.
- `create`: `NotExist` to a live state.
- `destroy`: a live state to `NotExist`.

Repeated same-state generation snapshots and ordinary scheduling changes
are not lifecycle edges. The catalog preserves order and timestamps,
without pairing edges or inferring a missing lifetime endpoint.
It is not a pprof sample profile or a Chrome trace.

```sh
go -C tools/go-trace run ./goroutines < request.trace > goroutines.json
go -C tools/go-trace run ./goroutines -functions < request.trace > named.json
```

The default omits function names. With `-functions`, `target_top_function`
is the first recorded target transition-stack frame's function, if known;
on a creation, `context_top_function` is the first recorded event-stack
frame's function (the creator's context). These are separate stacks, not
one synthesized "parent" stack. The first target function on a creation
may be a runtime wrapper, not a source-level function declaration. The
first target function on an initial observation can be a blocking frame.
An unresolved first frame remains unknown even if its caller is named.
Paths, PCs and arbitrary log contents are not exported. Function names
may contain private package names; review the optional output before
sharing.

The [Go reader's state-transition implementation](https://github.com/golang/go/blob/go1.27.1/src/internal/trace/event.go)
distinguishes creation, destruction, and status observations. In the
[ordering implementation](https://github.com/golang/go/blob/go1.27.1/src/internal/trace/order.go),
a status for a previously unknown goroutine in the initial generation
has old state `GoUndetermined`; later status snapshots preserve the
known state. This is reader-derived classification, not an invented
creation time.

## Worked example

The owned fixture [workload](testdata/workload/main.go) creates a
goroutine before the trace, runs a short worker entirely within the
trace, and starts another worker that ends only after tracing stops.
In the saved capture, the catalog records:

| Goroutine | First lifecycle observation | Last lifecycle observation |
| --- | --- | --- |
| 5 | waiting status, 11537395307393536 ns | destroy, 11537395307395264 ns |
| 9 | create, 11537395307405952 ns | destroy, 11537395307406656 ns |
| 10 | create, 11537395307407552 ns | no recorded destroy |

One row:

```json
{"kind":"create","trace_time_ns":"11537395307405952","goroutine_id":"9","context_goroutine_id":"1","from":"not-exist","to":"runnable","target_top_function":"main.shortWorker","context_top_function":"main.main"}
```

The short worker has an observed lifetime of 704 ns; elapsed time is
not CPU time. For G5, subtracting the first status timestamp from the
destroy timestamp would only measure the observed interval, not its
lifetime. The source fixture explicitly releases and waits for G10
after trace stop: its missing destroy is not evidence of a leak.

IDs and times are decimal strings so no JSON floating-point consumer
needs to round them. Times are in the reader's trace clock, not UTC.
`context_goroutine_id` is the reader's contextual goroutine (which may
be different from the target or `-1` for no goroutine). It is not an
ownership or application-task identifier. Use the exact trace clock
from the same capture when correlating catalog rows to EV Profiler
elapsed events; an initial status observation is not a trace-wide
snapshot of every goroutine at a single instant.

No creation endpoint implies unknown birth time; no destruction endpoint
implies unknown death time. Overlapping FlightRecorder snapshots may
repeat edges, and goroutine IDs from independent process executions
are not identity keys. Do not add counts from overlapping captures,
determine live goroutine count by subtracting only catalog totals, or
interpret every unfinished row as a leak. Use runtime/metrics gauges and
the actual goroutine or goroutineleak profile for the complementary
process-wide evidence.

## Bounds

The input cap is 256 MiB. The catalog retains at most 200,000 edges,
4 KiB UTF-8 per optional function name and 8 MiB cumulative function
name bytes. All integers, state labels, and fixed JSON punctuation have
bounded size; escaped names expand by at most six times their source
bytes. The typed record blocks grow to at most 4,096 rows each; earlier
blocks are never copied. This is a representation limit, not a hard
process heap cap. The complete native reader stream and physical EOF
must validate before any output. Writer errors can leave partial output;
a valid trace still does not imply complete process history.
