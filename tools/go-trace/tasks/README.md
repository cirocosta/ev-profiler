# Inspect recorded Go task boundaries

A Go runtime trace task can span multiple goroutines. Regions belong to
individual goroutines, while task begin and end events identify the
operation itself. The regular elapsed converter preserves task IDs on
region/log events but does not reconstruct task lifetimes. Use this
separate opt-in catalog for exact task begin/end observations, including
parent IDs and cross-goroutine endpoints.

```sh
go -C tools/go-trace run ./tasks < request.trace > tasks.json
go -C tools/go-trace run . -log-point phase=sent -log-point phase=reply < request.trace > elapsed.json
ev-profiler marks elapsed.json --go-task 2 --json
```

The catalog is not a stack profile or Chrome trace. It retains one row
per TaskBegin or TaskEnd in native reader order:
```json
{"kind":"begin","trace_time_ns":"11528304259931904","task_id":"3","parent_task_id":"2","goroutine_id":"1","type":"parse"}
{"kind":"end","trace_time_ns":"11528304259938496","task_id":"3","parent_task_id":"2","goroutine_id":"10","type":"parse"}
```

All integers are exact decimal strings; trace timestamps are not Unix
timestamps. The goroutine ID is the contextual emitter, not ownership
of the work performed by the task. The parent/type on a TaskEnd are **reader-derived** from
an observed TaskBegin, not independent metadata emitted at the end.
The [Go trace reader ordering implementation](https://github.com/golang/go/blob/go1.27.1/src/internal/trace/order.go)
normalizes a root parent to the no-task sentinel
18446744073709551615, and sets an end with no matching begin to that
sentinel and an empty type. An empty type can also be a legitimate
task name. Do not treat these fields alone as proof of a missing begin,
or a root-parent sentinel as proof the parent is known.

The native reader permits repeated ends and reused IDs after an end.
A second native fixture (testdata/repeated.trace) contains a task with
a repeated end, which the reader reports with empty metadata, and a
different task with a genuinely empty type at both edges. Both types
of observation stay in the catalog without deduplication.
This catalog preserves every observation, not a derived duration,
task tree, or guaranteed unique request key. For an intended one-task
operation, first verify an unambiguous begin and end in the same
recording with nondecreasing timestamps; do not join by goroutine.
Missing endpoints can reflect capture boundaries or instrumentation.
Task IDs can be reused across executions; overlapping snapshots can
repeat the same events. Neither numeric equality nor an identical
binary establishes cross-capture identity.

## Worked native example

The owned fixture `testdata/workload/main.go` creates an outer request
and nested parse task, then ends both on a worker goroutine. It also ends
a task begun before tracing and begins one that ends after tracing stops.
In the saved native Go 1.27.1 recording:

| Task ID | Begin G | End G | Parent | Observed elapsed ns |
|---|---:|---:|---|---:|
| 1 | absent |1|unknown|unknown|
| 2 |1|10|no parent|7,360|
| 3 |1|10|2|6,592|
| 4 |1|absent|no parent|unknown|

For this particular unambiguous operation, task 2 has begin
11528304259931392 and end 11528304259938752. Its task elapsed time
is 7,360 ns, not CPU time. The child is nested in this fixture; task
parentage by itself does not prove lifetime containment for every trace.
The parent and child lifetimes overlap, so adding their elapsed
times would double-count the overlap.

```sh
go -C tools/go-trace run . \
  -log-point phase=sent -log-point phase=reply -log-point phase=processed \
  < tools/go-trace/tasks/testdata/request.trace > elapsed.json
ev-profiler marks elapsed.json --go-task 2 --json
ev-profiler marks elapsed.json --go-task 3 --json
```

For the saved fixture, EV Profiler gives origin 11528304259932288 and
task 2 points at relative 0 ns and 6,400 ns on different tracks. Task 3
has one point at 5,888 ns. The parent begin/end relative to that origin
are -896 and 6,464 ns. Task lifetime is not the same as the logged
sent-to-reply interval; the begin predates the elapsed export origin.
Keep negative relative coordinates rather than clamping or inventing
a mark. Read the exact `recording.origin_ns` from the **same** recording
and retain integer arithmetic.

## Bounds and privacy

Task types are application-defined strings. The catalog explicitly
exports them; use saved recordings you control, and review names before
sharing. It does not export arbitrary log message contents, open
executables, or read a running program. The input cap is 256 MiB,
with at most 200,000 edges, 4 KiB UTF-8 per type and 8 MiB cumulative
type bytes. Invalid UTF-8 is rejected rather than silently replaced.
The catalog retains typed edges in geometrically growing blocks capped at
4,096 edges per block (and the remaining total edge budget), so growing
the catalog does not copy earlier edges. It validates the recording to
physical EOF and enforces limits before writing JSON; these are representation limits, not hard process
heap caps. A writer failure may leave partial output. Physical EOF is
not evidence that every event was captured.

```sh
go -C tools/go-trace test ./tasks
go -C tools/go-trace build -o /tmp/go-task-workload ./tasks/testdata/workload
/tmp/go-task-workload > /tmp/request.trace
go tool trace -d=parsed /tmp/request.trace
go -C tools/go-trace run ./tasks < /tmp/request.trace
```

The exact fixture and native tool output verify cross-goroutine ends,
parent metadata, and incomplete capture boundaries. New captures have
different timestamps and goroutine IDs.
