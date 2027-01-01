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

The timestamp is the exact Go trace nanosecond clock expressed as decimal
seconds, not a wall-clock timestamp. `summary --json` reported origin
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

For comparison with the region/GC converter, use the original absolute
trace timestamps (each recording's origin plus its relative time).
These two exports may have different origins and tracks. The sample
export contains no regions, so `--during` is not available there.
Neither overlap with a region nor an actor annotation establishes cause
or measured time on CPU. The selected recording's span is the time
between its retained earliest and latest points, not the entire trace.

## Limits and reproducibility

Input and encoded output are limited to 256 MiB; output is buffered in
bounded slabs until the native trace reader validates the recording. The
limits are encoded bytes, not a hard process memory cap; the reader,
stack scratch and track table also consume memory. At most 2,000,000
sample observations, 8,192 actor/thread tracks and 1,024 frames per
stack. Frames with both a zero PC and an empty name are skipped. A sample with
no usable stack is retained as a header-only observation if at least one
sample has a usable stack. If all lack stacks, no CPU samples were
recorded, or the reader detects invalid/truncated input, conversion
fails without publishing output. The line-oriented compatibility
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
