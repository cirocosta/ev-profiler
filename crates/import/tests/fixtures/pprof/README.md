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
