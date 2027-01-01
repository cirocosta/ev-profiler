# pprof fixtures

Profiles written by Go's `runtime/pprof`, and what `go tool pprof` says
about them. The test `tests/it/pprof_fixtures.rs` reads each profile and
compares every function's flat and cumulative value with the tool's.

| File | What |
| --- | --- |
| `cpu.pprof` | CPU profile: `samples/count`, `cpu/nanoseconds` |
| `allocs.pprof` | `allocs` profile: `alloc_objects`, `alloc_space`, `inuse_objects`, `inuse_space`. Samples carry a numeric `bytes` label. `alloc_space` is the default sample type. |
| `mutex.pprof` | `contentions/count`, `delay/nanoseconds` |
| `block.pprof` | `contentions/count`, `delay/nanoseconds` |
| `*.<sample type>.top` | `go tool pprof -top` for that sample type |
| `workload/` | the program that was profiled |

Made with go1.27.4 on darwin/arm64:

```sh
cd workload
go build -trimpath -o workload . && ./workload
go tool pprof -top -nodecount=0 -nodefraction=0 -unit=ns -sample_index=cpu cpu.pprof
```

The `.top` files are that output without its `File`, `Time` and
`Duration` lines. Units: `ns` for time, `B` for bytes, `count` for the
rest.

`-trimpath` keeps source paths relative to their module. In each profile
we replaced the executable path in the protobuf string table with
`/work/workload` before recompressing it. This keeps the binary name
used by the importer and leaves the samples and `.top` results unchanged.


## Goroutine and leak snapshots

`goroutine-workload/goroutines.go` was compiled with Go 1.27.1 linux/amd64
using `go build -trimpath -o goroutines goroutines.go` in a disposable
directory. The process has one reachable, parked worker and later starts
two workers blocked on unreachable channels. It writes three native
binary profiles, then exits. The runtime's leak profiler runs a GC cycle;
do not infer that a zero result proves there are no leaks.

| File | Capture |
| --- | --- |
| `no-leaks.pprof` | `goroutineleak`: zero detected before starting the two workers |
| `goroutines.pprof` | ordinary `goroutine`: four, including the capturing goroutine |
| `leaks.pprof` | `goroutineleak`: two detected, in the abandoned worker stack |

The capture was repeated five times with the same counts. As above, the
executable path was replaced by `/work/goroutines` in the protobuf string
table before recompressing. The CLI integration test uses only saved fixtures to compare counts and
exercise a zero-to-nonzero weight diff; the profile supplies no clock.

## Empty contention snapshots

`contention-workload/main.go` was built with Go 1.27.1 Linux/amd64
(`go build -trimpath -o fixture main.go`). Each mode and profile kind
was captured in a separate process in a disposable directory:

```sh
for mode in idle disabled contended; do
    mkdir -p "$mode"
    (cd "$mode" && ../fixture block "$mode" && ../fixture mutex "$mode")
done
```

The idle mode enables profiling without the contended workload; the
disabled mode runs the workload without enabling the two profilers.
Both kinds are genuinely sample-free in those two modes. The positive
block capture has two sample rows, 80 recorded contentions and
337,420,023 ns delay; the positive mutex capture has one sample row,
79 recorded contentions and 250,412,942 ns delay. All six headers record
period 1, `contentions/count`; each declares both count and delay.
Results may vary on regeneration. We replaced the executable path
in the protobuf string table with `/work/contention-fixture` before
recompressing. Compare same kinds/settings only; empty disabled profiles
do not establish an absence of real waiting.
