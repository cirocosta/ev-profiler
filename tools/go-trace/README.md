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
JSON is written. A trace with no complete regions also fails. Aggregate
pprof exports lack these boundaries and cannot supply a region clock.

## Limits and tests

Input and buffered output are each limited to 256 MiB. The converter
allows up to 8,192 goroutine tracks, 2,000,000 starts and a depth of
1,024, including pending regions. The [Chrome and model limits](../../docs/formats.md#limits)
also apply when loading the result. Check names and task IDs before
sharing a converted trace.

Run `make check-go-trace` from the repository root to build the CLI,
run Go vet and exercise the converter and queries. This check is separate
from `make check` so Rust users need no Go installation.
