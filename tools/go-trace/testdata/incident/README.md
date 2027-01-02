# Why did a request take so long?

A CPU profile alone cannot tell whether a slow request spent time queued,
blocked on a resource, or waiting for a Go processor. This worked example
uses one saved execution trace and its co-captured CPU profile to separate
those questions using EV Profiler. No server, live traffic or production data
is involved.

## Workload

The [generator](main.go) deliberately sends two tasks through one worker.
The slow request waits for a channel to be released before running a CPU loop with a 120 ms wall-time deadline. The second request is queued behind it and performs the same
loop without the resource wait. An unrelated goroutine runs the same CPU
function concurrently. The durations set in the generator are workload
controls, not expected profiler results.

```mermaid
sequenceDiagram
    participant D as Dispatcher
    participant Q as Buffered queue
    participant W as One worker
    participant B as Background CPU worker
    D->>Q: Task 1 accepted (log)
    Q->>W: Task 1 started (log)
    W->>W: request.slow region; blocked on release
    D->>Q: Task 2 accepted (log)
    B->>B: Concurrent CPU work
    D->>W: Release channel
    W->>W: Runnable then CPU work
    W->>W: Task 1 completed (log)
    Q->>W: Task 2 started (log)
    W->>W: request.queued region; CPU work
    W->>W: Task 2 completed (log)
```

The phase logs belong to the original task even when emitted by different
goroutines. Both worker regions run on the **same** goroutine. A request
waiting in the application queue is not necessarily a runnable goroutine;
there may not be a separate goroutine for it at all.

## Reproduce the analysis

From the repository root, with Go 1.26 or later, Python 3 and a built
`ev-profiler` CLI on PATH (the saved capture was generated with Go 1.27.1;
use a native Go reader that supports its format):

```sh
fixture=tools/go-trace/testdata/incident
go -C tools/go-trace run . -blocks -runnable -syscalls -stw -gc-assists \
  -log-point phase=accepted -log-point phase=started -log-point phase=completed \
  -check-log-pair-start phase=accepted -check-log-pair-end phase=completed \
  < "$fixture/incident.trace" > elapsed.json

go -C tools/go-trace run ./samples -source-lines \
  < "$fixture/incident.trace" > points.perf.txt

ev-profiler marks elapsed.json --go-task 2
ev-profiler spans elapsed.json --track all --during request.slow --json
ev-profiler summary points.perf.txt --format perf-script --track all --json

python3 "$fixture/verify.py" "$fixture/incident.trace" \
  "$fixture/incident.pprof" elapsed.json points.perf.txt
```

The converter pair-check diagnostic reports two complete accepted/completed
pairs with no duplicate, reversed, missing or unattributed points.
Check the third phase separately: the verifier requires exactly one each
of accepted, started and completed, on the expected task. A missing
endpoint does not establish queue or request time.

The saved fixture's `marks` output, with elapsed origin
`11540873221989760` ns and track-to-goroutine IDs resolved:

| Task | Phase | Emitting goroutine | Relative ns |
| --- | --- | ---: | ---: |
| 1 | accepted | 1 | 153600 |
| 1 | started | 11 | 263168 |
| 1 | completed | 11 | 220917952 |
| 2 | accepted | 1 | 271360 |
| 2 | started | 11 | 220918720 |
| 2 | completed | 11 | 340935296 |

The recorded task ID (not the emitter) connects the phases. Here
accepted is logged immediately before enqueue and started just after
dequeue, so this is admission-to-start latency, including any enqueue and
dispatch overhead. This is not inferred from a Go scheduler state.

### What was slow?

Use the region occurrence's **range**, not its sample/weight columns in
an all-track query. For example, the saved `request.slow` occurrence
has an elapsed range of 220,647,232 ns, but the all-track interval weight
is 1,103,946,240 ns because concurrent goroutine work overlaps. On just
the worker track (12 in this export) its occurrence weight is 220,647,232 ns.

```sh
ev-profiler spans elapsed.json --track 12 --during request.slow --json
ev-profiler spans elapsed.json --track 12 --during 'Go block: chan receive' --json
ev-profiler spans elapsed.json --track 12 --during 'Go wake-to-run' --json
```

The verifier cross-checks each complete resource block and runnable
interval against `go tool trace -d=parsed` and EV occurrence ranges.
It clips these intervals to the same worker's request region, rejects
overlapping classified intervals, and sums only the clipped endpoints.
It excludes the other goroutines' waits and the synthetic GC lanes.
Here are the exact observed values, displayed in milliseconds:

| Measurement (ms) | Task 1: slow | Task 2: queued |
| --- | ---: | ---: |
| Accepted → completed | 220.764352 | 340.663936 |
| Accepted → started | 0.109568 | 220.647360 |
| Worker region elapsed | 220.647232 | 120.012608 |
| Observed resource wait within region | 100.639872 | 0 |
| Observed runnable wait within region | 0.004736 | 0.001856 |
| Unclassified remainder of region | 120.002624 | 120.010752 |

The second request took longer despite spending no recorded time blocked
on a resource in its worker region. Its delay happened before the worker
started. The first request waited mainly on the channel; its recorded
runnable delay was only a few microseconds. The remainder is **not measured
CPU time**. It may contain running time, syscalls, unobserved or unattributed
waits, or other activity. Do not subtract synthetic stop-the-world or
GC-assist durations from those sums: these lanes represent different,
potentially overlapping observations. Neither the absence of a complete
interval nor a short observed interval proves there was no missed wait.
Unmatched endpoints in the whole trace remain in the converter diagnostics.

## What was on CPU?

The point export has a separate origin (`11540873225008384` ns here).
It records individual CPU stack observations from the same trace. The
verifier uses exact integer arithmetic to translate each region's
half-open absolute interval into the point clock, then queries all actors
and the worker's literal actor prefix across its recorded OS threads
(the trailing space distinguishes G=11 from G=110).

| Recorded observations | Task 1 region | Task 2 region |
| --- | ---: | ---: |
| All actors in time window | 33 | 24 |
| Worker actor and time window | 11 | 12 |
| Native pprof request label (whole capture) | 11 | 12 |

For instance, the worker's selected sample count for the first request:

```sh
ev-profiler top points.perf.txt --format perf-script \
  --track 'prefix:Go trace G=11 ' --range 0ns..217897920ns

ev-profiler summary "$fixture/incident.pprof" \
  --pprof-keep-label request=slow --track 1
go tool pprof -symbolize=none -sample_index=samples -tags "$fixture/incident.pprof"
```

The region begins before the first retained CPU point, so the start of
the point query is clipped to zero, not the actual region start. The
point recording extent ends one nanosecond after the final decoded point;
the verifier checks that boundary with the real CLI. The end
comes from the recorded region endpoint minus the point origin. Selecting
by time only overcounts worker observations in this fixture. Selecting by
worker only mixes both requests – the worker handles both. The pprof label
discriminates them in the aggregate but does not supply event timestamps.
Here the native pprof label weights match the actor+time counts (11 and 12);
trace CPU annotations are best effort, and agreement is not guaranteed.
A point is an observation, not elapsed CPU time, and overlap is not proof of
causality. See [recorded CPU observations](../../samples/README.md) and
[resource and runnable intervals](../../README.md) for their independent
scope and limitations.

To regenerate, build the generator with `go build -trimpath -o fixture
main.go` and run it in a disposable directory; repeat the commands above
on its two files. The checked-in fixture is from one owned process and
contains only fixed synthetic labels. Fresh runs will produce different
clocks, actor IDs, observations and durations. The verifier checks exact
agreement for each recording, not an approximate timing threshold.
