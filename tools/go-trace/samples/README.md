# Timed CPU observations from a saved Go trace

Go's execution trace can contain recorded CPU stack samples while CPU
profiling is active. Unlike a pprof aggregate or an elapsed region, these
are individual timestamped observations. Go's [trace event contract](https://go.dev/src/internal/trace/event.go)
describes their execution context as a best-effort annotation. The
[runtime test](https://go.dev/src/internal/trace/trace_test.go) also allows
trace samples to be lost. Do not treat these counts as CPU duration or
proof that every pprof sample was captured.

This optional companion reads a saved Go trace and writes
**perf-script-compatible sample-count point records**. It does not run perf,
start profiling, open executables, or look up symbols. The existing
interval converter is unchanged; the outputs remain separate files.

From the repository root, with Go 1.26 or later:

```sh
go -C tools/go-trace run ./samples < cpu.trace > cpu.perf.txt
ev-profiler summary cpu.perf.txt --format perf-script --track all
ev-profiler top cpu.perf.txt --format perf-script --track all
```

Opt in to recorded source files and lines where useful:

```sh
go -C tools/go-trace run ./samples -source-lines < cpu.trace > cpu-located.perf.txt
ev-profiler top cpu-located.perf.txt --format perf-script --track all --by observed-line
```

Review the export before sharing. The default omits source paths, but Go
function names, recorded addresses and execution IDs can still be
sensitive. The exporter retains the observed OS thread ID and groups
tracks by the goroutine annotation and recorded thread together. The
event is explicitly named `go.trace.cpu`; no PID, binary module, CPU
number, sampling period or inline annotation is invented. Missing or zero
goroutine context is labelled `unknown`; a missing thread ID cannot be
represented and causes an error. For unnamed frames with a recorded PC,
the existing importer uses its normal unknown-symbol handling. Other
display-name normalization is the existing perf-script reader behavior.

An example from the bundled owned native fixture on Linux/amd64 (Go
1.27.1):

```text
Go trace G=12 1184231 11490472.200008448: go.trace.cpu:
    4d17bc main.chew ([unknown])
        ./main.go:20
```

The timestamp is the Go trace **reader's decoded nanosecond timestamp**
expressed exactly as decimal seconds, not a wall-clock timestamp or a
claim of nanosecond acquisition precision. The pinned
[x/exp reader](https://github.com/golang/exp/blob/e3970619a1a4/trace/reader.go#L145-L148)
advances any event at or before the last emitted event to the last
timestamp plus 1 ns. This normalization also applies to CPU observations.
For this fixture, `go tool trace -d=wire` reports 15,625,000 ticks/s
(64 ns per tick). The first two CPU observations are eight ticks apart;
all 110 raw CPU timestamps, converted at that frequency, agree with
the decoded CPU timestamps. `summary --json` reported origin
`11490472200008448` and four tracks:

| Recorded goroutine | Recorded thread | Observations |
| ---: | ---: | ---: |
| 12 | 1184231 | 43 |
| 11 | 1184229 | 43 |
| 12 | 1184229 | 12 |
| 11 | 1184231 | 12 |

View all 110 observations using `--track all`. To group all observed
threads for one recorded goroutine, use a quoted literal prefix
(including the trailing space):

```sh
ev-profiler top cpu-located.perf.txt --format perf-script --track 'prefix:Go trace G=12 '
```

The fixture selects 55 observations for goroutine 12. The native
pprof co-capture also reported 55 samples per labelled worker, but this
agreement in one fixture is not a guarantee. The trace does not
carry the pprof label itself, and the recorded actor can be inconsistent
with a scheduler-state transition.

To inspect a particular moment, the range is relative to the **sample
export's** origin. This fixture's first two observations are separated
by 512 ns; both retain independent one-sample windows:

```sh
ev-profiler top cpu-located.perf.txt --format perf-script --track all --range 0ns..1ns
ev-profiler top cpu-located.perf.txt --format perf-script --track all --range 512ns..513ns
```

For comparison with the region/GC converter, use the absolute decoded
trace timestamps (each recording's origin plus its relative time).
These two exports may have different origins and tracks. A 1 ns query
window distinguishes decoded points; it does not establish 1 ns clock
resolution or physical ordering of tied raw observations. The sample
export contains no regions, so `--during` is not available there.
Neither overlap with a region nor an actor annotation establishes cause
or measured time on CPU. The selected recording's span is the time
between its retained earliest and latest points, not the entire trace.

## Investigate CPU observations during one region

A slow application region is not necessarily a CPU bottleneck: it can include waiting, and unrelated goroutines can be active at the same time. Use the elapsed converter to locate a complete region and the sample exporter to inspect **recorded CPU observations** on its goroutine during that time. Neither export alone makes a task-to-CPU attribution.

The [owned fixture](testdata/correlate/main.go) runs one labelled request worker (prepare, selected, finish) alongside an unrelated worker doing the same CPU function. The saved co-capture was generated with Go 1.27.1 on Linux/amd64. Both workers migrate between OS threads in this recording.

```mermaid
flowchart LR
    A[Same saved Go trace] --> B[Elapsed regions]
    A --> C[CPU sample points]
    B --> D[Region actor and absolute half-open time window]
    C --> E[All recorded thread tracks for actor]
    D --> F[Intersect exact clocks and actor]
    E --> F
    F --> G[Count observations and inspect sampled source sites]
```

Run from the repository root with the built EV Profiler CLI on PATH:

```sh
fixture=tools/go-trace/samples/testdata/correlate
# Both exports must use this SAME saved trace.
go -C tools/go-trace run . < "$fixture/cpu.trace" > elapsed.json
go -C tools/go-trace run ./samples -source-lines < "$fixture/cpu.trace" > points.perf.txt
ev-profiler spans elapsed.json --format chrome-trace --track all \
  --during selected --json > selected.json
ev-profiler summary points.perf.txt --format perf-script --track all --json > points.json
```

Read the one occurrence's `track` and `range_ns`, and find that track's `tid` in `recording.tracks` (a Go goroutine ID in the elapsed export). The sample export's `tid` is instead an OS thread ID. Its track **name** contains the Go goroutine annotation. The origins can differ, even for one capture, because each export retains different events. Convert the region's endpoints into the point export's relative coordinates using integer arithmetic:

```python
import json
r = json.load(open("selected.json"))
p = json.load(open("points.json"))
assert r["occurrences"]["total"] == 1  # select a single complete occurrence
row, = r["occurrences"]["rows"]
actor = next(t["tid"] for t in r["recording"]["tracks"]
             if t["number"] == row["track"])
a, b = [int(r["recording"]["origin_ns"]) + v for v in row["range_ns"]]
origin = int(p["recording"]["origin_ns"])
lo, hi = a - origin, b - origin
print(actor, lo, hi)
# 1 195965312 595971520
```

The fixture's absolute selected interval is `[11529226683972672, 11529227083978880)` ns. The elapsed and point origins are respectively 11529226483958272 and 11529226488007360 ns. Do not parse origin strings as JavaScript-style floating-point numbers; these values exceed 2^53. If a region begins before the first retained sample, clip a negative relative start to zero **for the point query only**; do not change the original region duration. If it lies entirely outside the retained point extent, there are no matching recorded points, not evidence of no CPU activity. Query half-open intervals, including a point at the start but excluding one at the end.

```sh
ev-profiler top points.perf.txt --format perf-script \
  --track 'prefix:Go trace G=1 ' --range 195965312ns..595971520ns \
  --by observed-line --limit 4
```

The trailing space in the track prefix matters: it distinguishes G=1 from G=10, for example. This saved capture gives these independently checked results (`go tool trace -d=parsed` counts agree exactly):

| Scope | Recorded observations |
| --- | ---: |
| All actors/all retained times | 150 |
| All actors/selected region time only | 80 |
| G=1/all retained times | 81 |
| G=1 **and** selected time | 41 |

`top --by observed-line` in the last scope reports own weights of 15, 10, 9 and 7 at `correlate/main.go` lines 22, 23, 21 and 20 respectively, all 41 with recorded source-line evidence. Time-only counts include 39 observations from the unrelated worker; actor-only includes 40 outside the selected region. The region elapsed duration was 400,006,208 ns, not the CPU sample weight converted to nanoseconds.

The co-captured pprof label has a different meaning:

```sh
ev-profiler summary "$fixture/cpu.pprof" \
  --pprof-keep-label role=request-worker --track 1 --json
# selection.weight = 81 (aggregate sample count, 19 sample messages)
```

This agrees with the G=1 whole-capture count in this fixture, but the label is attached to all of that worker's phases. The aggregate file cannot select a time window. Trace CPU actor annotations are best effort; matching actor/time is not a guarantee that the task caused the sampled work, or that every pprof observation appeared in the trace. Do not attribute every concurrent sample inside a task's lifetime to that task, particularly when tasks span goroutines or overlap. The separate [task catalog](../tasks/README.md) is useful for checking observed begin/end and parent metadata, not CPU ownership.

To regenerate the fixture in a disposable directory, build its Go source with `go build -trimpath`; a new recording may have different IDs, counts, and timestamps. The checked-in original trace and pprof are small, immutable inputs generated solely by the fixture. The `TestRegionCPUCorrelation` test checks the native reader against the sample export and the real CLI when `EV_PROFILER` is set.


## Flight recorder snapshots can overlap

Go's [FlightRecorder](https://pkg.go.dev/runtime/trace#FlightRecorder) keeps a
moving trace window. While CPU profiling is enabled, that window can include
CPU observations. The two saved snapshots in [testdata/flight](testdata/flight)
come from one owned Go 1.27.1 Linux process, performing two 350 ms CPU phases
and calling `WriteTo` after each. The recorder retained both phases (a
one-minute minimum age and 4 MiB size target). Build the generator with
`go build -trimpath -o fixture main.go` and run it in a disposable directory;
a fresh run may record a different number of samples. These settings are
for this short laboratory experiment, not production recommendations.

```sh
for name in first second; do
  go -C tools/go-trace run ./samples -source-lines \
    < "tools/go-trace/samples/testdata/flight/$name.trace" > "$name.perf.txt"
  ev-profiler summary "$name.perf.txt" --format perf-script --track all --json
done
```

| Saved snapshot | Native observations | EV Profiler weight | Sample extent (ns) |
| --- | ---: | ---: | ---: |
| First | 35 | 35 | 339,995,649 |
| Second | 70 | 70 | 689,995,585 |

Both exports have the same recording origin, `11491378735007104` ns.
The first 35 complete records in the second export are byte-identical to
the first export (including timestamps, thread, goroutine and stack).
The native `go tool trace -d=parsed` command confirms the 35 and 70
`StackSample` events. The co-captured pprof recorded 70 samples, but that
agreement does not imply complete sampling for other captures. Go's
[runtime trace CPU reader](https://go.dev/src/runtime/tracecpu.go) can
discard overflow records and samples with no identifiable thread.

Adding the two exports here produces 105 observations, including 35
duplicates. The point importer does not treat separate snapshots as
a capture set and does not deduplicate them. To inspect newly retained
observations in this **specific** second snapshot, use the exact boundary
at the end of the first (half-open ranges, relative to the second origin):

```sh
ev-profiler top second.perf.txt --format perf-script --track all \
  --range 339995649ns.. --json
# selection.weight = 35
```

For other snapshots of the same known recording, compare the actual
absolute decoded trace bounds before calculating relative ranges; origins
may differ, the decoder may normalize tied timestamps differently at
capture boundaries, and a later snapshot may have evicted older events.
A snapshot is not guaranteed to be up to date exactly at the call to
`WriteTo`. Do not
assume that equal clocks, thread IDs, goroutine IDs or stack labels from
independent programs or recorder lifetimes identify the same observation.
Neither counts nor overlap establish elapsed CPU time.

## Limits and reproducibility

Input and encoded output are limited to 256 MiB; output is buffered in
bounded slabs until the native trace reader validates the recording. The
limits are encoded bytes, not a hard process memory cap; the reader,
stack scratch and track table also consume memory. At most 2,000,000
sample observations, 8,192 actor/thread tracks and 1,024 frames per
stack. Validated multi-frame suffixes can be reused when the native reader
reports the same stack handle. Each observation still gets its own exact
decoded timestamp and execution context. The cache holds at most 256
stack handles and output offsets, not another copy of their encoded
bytes; reader synchronization clears it. A generation with no reuse
after 64 distinct multi-frame stacks bypasses the cache until the next
synchronization. Single-frame and empty stacks use the ordinary encoder.
The encoded output limit is unchanged. Frames with both a zero PC and
an empty name are skipped. A sample with no usable stack is retained as
a header-only observation if at least one sample has a usable stack. If all lack stacks, no CPU samples were
recorded, or the reader detects invalid/truncated input or premature
EOF before physical stream exhaustion, conversion fails without publishing output. The line-oriented compatibility
format rejects ambiguous/control-bearing labels instead of silently
misreading a symbol/source line, including literal names that collide with
the reader's unknown/stackless sentinels; missing/invalid line numbers remain
unknown. EV Profiler's existing import/model limits also apply.

`testdata/cpu.trace` is a small owned synthetic co-capture from the
[testdata generator](testdata/capture/main.go), built with
`go build -trimpath -o fixture main.go` using Go 1.27.1 and run in a
disposable directory. It starts trace and CPU profiling, runs two
labelled workers, then stops both. The trace contains no personal source
directory paths. A fresh run can produce different samples. The native
oracle is `go tool trace -d=parsed cpu.trace`; the test asserts the
exact output checksum from the saved trace (optional source and default
[no source] paths) and, when `EV_PROFILER` is set, real CLI point
counts, observed lines, exact adjacent timestamp selections and tracks.

```sh
make check-go-trace
go -C tools/go-trace test ./samples -run '^$' -bench BenchmarkEncodeSamples -benchmem -count=5
```

The benchmark encodes a deterministic 100,000-sample, eight-frame
workload; it measures only text encoding, not sampling or CPU behavior
of the captured application.

To benchmark replay (native decoding plus text export) rather than
encoding alone, use the included owned workload in a disposable directory:

```sh
fixture_dir=$(mktemp -d)
go build -trimpath -o "$fixture_dir/fixture" tools/go-trace/samples/testdata/replay/main.go
(cd "$fixture_dir" && ./fixture && ./fixture -distinct)
EV_GO_CPU_TRACE="$fixture_dir/repeat.trace" \
EV_GO_CPU_TRACE_DISTINCT="$fixture_dir/distinct.trace" \
  go -C tools/go-trace test ./samples -run '^$' \
    -bench BenchmarkConvertNativeTrace -benchmem -count=5
```

The generator takes about 13 seconds and uses four CPU workers. It writes
two traces and two co-captured CPU profiles; keep them private. The
repeated workload uses stable recursive stack depths; the distinct control
changes them frequently. Native sample counts and stack diversity vary
by machine and run. The default benchmark also exercises two small saved
traces. `BenchmarkStackCacheDistinct` is an encode-only adversarial
control with no repeated stack handles.
