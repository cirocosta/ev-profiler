# Inspect incremental garbage-collection sweeps

Go traces record when incremental sweeps begin and end on a logical Go
processor (P), and report two byte counters at each observed end.
The regular elapsed-interval converter does not retain these attributes.
Use the optional sweep catalog to examine allocation-heavy regions without
conflating sweep activity with GC mark assists or stop-the-world time.

```sh
go -C tools/go-trace run ./sweeps < assist.trace > sweeps.json
go -C tools/go-trace run . -gc-mark -stw -gc-assists < assist.trace > elapsed.json
ev-profiler spans elapsed.json --track all --during allocate --limit 100000 --json
```

The catalog is not a stack profile or Chrome trace. It has one row per
recorded sweep **end**, in native reader order. If a matching begin was
observed for that processor, the interval is retained; otherwise
`begin_ns` is null. A RangeActive snapshot does not reveal the start.
An observed end still provides its recorded bytes even if the begin is
missing; do not ascribe these bytes to a time window or infer a duration.
`unmatched_begins`, `unmatched_ends`, and `active_without_begin` count
these boundary observations, not lost work or GC cycle counts.

```json
{"proc":"1","begin_ns":"11485054194836160","end_ns":"11485054194871232","bytes_swept":"3031040","bytes_reclaimed":"110912"}
```

The processor is a Go scheduler resource, not an OS thread or goroutine.
Its identity is local to the recording. All row integers are exact decimal
strings, on the reader trace clock (not Unix time). The recorded
`bytes swept` counts span size visited by the sweeper, and
`bytes reclaimed` counts freed object-slot bytes, according to Go
1.27.1 [runtime sweep bookkeeping](https://github.com/golang/go/blob/go1.27.1/src/runtime/mgcsweep.go)
and [trace sweep events](https://github.com/golang/go/blob/go1.27.1/src/runtime/traceruntime.go).
These are not cumulative allocated bytes, unique bytes over the whole
recording, heap-object gauge changes, or bytes returned to the OS. The
[trace heap-object label](../metrics/README.md) measures the GC pacer
estimate, which can drop at mark termination before objects are swept;
do not reconcile that drop directly with these sweep counters.
The same memory can be visited in multiple sweeps. The runtime emits
these trace ranges only inside traced sweep loops with at least one
span swept: an absent event is not proof that no sweeping occurred. Do not divide
reclaimed bytes by an incomplete interval or treat elapsed time as CPU time.

## Combining with EV Profiler

The checked-in owned Go 1.27.1 allocation workload contains 182 complete
sweep intervals (91 each on P0 and P1), exactly 434,618,368 recorded bytes
swept and 97,793,376 bytes reclaimed across those ends. The sum of the
individual elapsed intervals is 11,214,354 ns, but the union of these
intervals across both processors is just 5,976,978 ns. The latter is time
during which at least one P has a recorded sweep, not CPU consumption.

```sh
go -C tools/go-trace run ./sweeps < tools/go-trace/sweeps/testdata/assist.trace > sweeps.json
go -C tools/go-trace run . -gc-mark -stw -gc-assists < tools/go-trace/sweeps/testdata/assist.trace > elapsed.json
ev-profiler spans elapsed.json --track all --during allocate --limit 100000 --json > allocate.json
ev-profiler spans elapsed.json --track all --during "GC concurrent mark phase" --limit 100000 --json > mark.json
```

Use the exact `recording.origin_ns` from the **same saved trace** elapsed
export to place a sweep on its relative timeline. For example the row above
begins at relative 485,056 ns and ends at 520,128 ns when the origin is
11,485,054,194,351,104 ns. The 5,976,978 ns union in this fixture overlaps
the union of two allocation regions, but none of the recorded global
concurrent mark intervals. This is not a general rule for arbitrary
traces, nor proof that a sweep caused latency on a particular goroutine.
Use endpoint ranges rather than summed multi-track `weight` values.
Any partial overlap is only a time relationship; the byte counters belong
to the complete recorded sweep accounting, not a proportional share of
an overlapping interval.

Two owned FlightRecorder snapshots independently contained 89 and 177
complete sweeps; all 89 from the first were also observed identically in
the second. Do not add their counts or byte totals as independent work.

## Bounds and reproducibility

The reader validates the saved trace to physical EOF before publishing
any JSON. The input cap is 256 MiB, with 100,000 ends and 65,536 concurrent
pending begins. Records have fixed width and serialization uses a bounded
scratch buffer; these item/input caps bound the catalog representation,
not the process heap of the pinned trace reader. Limit or input errors
produce no partial JSON; an output I/O failure may leave partial output.
Physical exhaustion does not establish that the capture is complete; see
[the upstream reader limitation](https://github.com/cirocosta/ev-profiler/issues/225).

```sh
go -C tools/go-trace test ./sweeps
go -C tools/go-trace test ./sweeps -run "^$" -bench BenchmarkSweep -benchmem
go -C tools/go-trace build -o /tmp/go-sweep-workload ./sweeps/testdata/workload
(cd /tmp && ./go-sweep-workload)
go tool trace -d=parsed /tmp/assist.trace
```

The saved fixture was generated from the included workload; new captures
naturally have different sweep counts, times and byte totals.
