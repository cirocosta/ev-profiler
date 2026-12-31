# Query Go execution traces

Use this optional converter to find slow calls to `runtime/trace.WithRegion`
or intervals between `StartRegion` and `End`. A region includes time spent
asleep, blocked or waiting to run. Its duration measures elapsed time.

From the repository root, use Go 1.26 or later to convert an execution
trace on stdin. The converter uses the pinned `golang.org/x/exp/trace`
reader. The Rust build and CLI do not require Go.

```sh
cargo build --locked
go -C tools/go-trace run . < regions.trace > regions.json
target/debug/ev-profiler spans regions.json
target/debug/ev-profiler spans regions.json --track all --during wait --slowest 1
target/debug/ev-profiler stacks regions.json --track all --limit 0
```

Replace `regions.trace` with a trace from `go test -trace` or
`runtime/trace.Start`. Replace `wait` with a name listed by `spans`.
Use the track number from the summary to inspect one goroutine.

## Reading the result

Each goroutine has one Chrome trace track. The synthetic process ID is 1
and `tid` is the Go goroutine ID. Regions stay together across OS thread
changes. Begin events retain the Go task ID in `args.task_id` in the
converted file. EV Profiler reads the intervals and names. It does not
use task IDs to join goroutines or import log messages.

The converter preserves the reader's nanosecond timestamps as decimal
microseconds. Add `recording.origin_ns` to the endpoints of a query's
`range_ns` to compare them with `go tool trace -d=parsed`. Nested regions
with the same name appear as separate stack frames. The `spans` command
counts the outermost occurrence of that name on each track. Use
`--track all` to rank waits across goroutines. Read the elapsed duration
from the occurrence's range. With several tracks, `--during` selects the
union of matching time windows and the weight can include concurrent work.
Use stack ancestry to distinguish it.

Only complete pairs become intervals. The converter counts unmatched
begins and ends on stderr. It keeps complete children of incomplete
regions. Reader errors, including detected truncation, fail before any
JSON is written. A trace with no complete selected intervals also fails.
Aggregate pprof exports lack these boundaries and cannot supply a region clock.

## Find the region that paid for a syscall

Add `-syscalls` to include time in the Go syscall state, even outside user
regions. After recording `sync.trace` with the
[sync example](https://github.com/cirocosta/ev-profiler/issues/132), run

```sh
go -C tools/go-trace run . -syscalls < sync.trace > sync.json
target/debug/ev-profiler stacks sync.json --track all --depth 1024 --limit 0
target/debug/ev-profiler spans sync.json --track all --during 'Go syscall' --slowest 1
```

Find `syscall.Fsync` in the leaf-first stacks. Follow each stack down past
`Go syscall` to the region on that goroutine. Sum the row's own time once
per stack for each region name. Both `first` calls contribute to `first`.
A concurrent call on another goroutine cannot inherit this region. For
one goroutine, select its track number instead of `all`. Add `--json`
for exact nanoseconds in `stacks.rows[].own`. Text output rounds times.

The interval starts on entry to the syscall state and ends as soon as
the same goroutine leaves it, even if it still has to wait to run. The
entry stack shares that interval. The rest of a region can include other
waits and unobserved operations. It does not measure CPU time.

In older Go 1.11 through 1.21 traces, the reader assigns 1 ns to
instantaneous nonblocking syscall events. Treat this as a placeholder.

A goroutine already in a syscall at capture start has no observed entry.
The converter counts unmatched entries and exits on stderr and skips
those calls. It keeps complete calls without an entry stack as
`Go syscall` alone and counts them separately.

## Limits and tests

Input and buffered output are each limited to 256 MiB. The converter
allows up to 8,192 goroutine tracks, 2,000,000 starts and a depth of
1,024. Pending intervals and each stack frame count toward these limits.
The [Chrome and model limits](../../docs/formats.md#limits)
also apply when loading the result. Check names, stacks and task IDs before
sharing a converted trace.

Run `make check-go-trace` from the repository root to build the CLI,
run Go vet and exercise the converter and queries. This check is separate
from `make check` so Rust users need no Go installation.
