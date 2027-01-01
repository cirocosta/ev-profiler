# Inspect recorded Go trace clock anchors

Go execution traces from Go 1.25 and later can include clock snapshots
that relate the execution trace's own clock, system monotonic clock and
wall clock. The [reader contract](https://pkg.go.dev/golang.org/x/exp/trace#ClockSnapshot)
describes these as near-simultaneous observations, not clock equivalence.

This diagnostic reports the anchors from a saved trace as an independent
JSON catalog. It does not rewrite timestamps in the existing region or
CPU sample exporters, compute elapsed CPU time, infer a UTC offset for
another capture, or synchronize machines. Use the recorded anchors as
context alongside EV Profiler's existing queries.

## Inspect a saved recording

From the repository root, with Go 1.26 or later:

```sh
go -C tools/go-trace run ./clocks < tools/go-trace/samples/testdata/cpu.trace
```

The bundled owned Linux/Go 1.27.1 fixture returns:

```json
{
  "schema": 1,
  "sync_events": 2,
  "clock_snapshots": [
    {
      "sync": 1,
      "sync_time_ns": "11490472198995072",
      "trace_ns": "11490472199009920",
      "monotonic_ns": "11490472199009891",
      "wall_unix_seconds": "1798824665",
      "wall_nanosecond": 271617240
    }
  ]
}
```

The companion uses the pinned reader's decoded values, not system
clocks sampled when the export runs. The `sync` index is local to the
reader, and `sync_time_ns` is the synchronization event's decoded time,
not the anchor's trace clock. The final Sync has no clock snapshot and
is included only in `sync_events`. Large decimal integers are strings
so JSON consumers do not round them to IEEE-754 doubles. Wall seconds
and nanoseconds are split to avoid overflowing an int64 nanosecond
timestamp. The catalog does not need a CPU profile or complete region.

## Correlate known co-captures

Use the **anchor's `trace_ns`**, not `sync_time_ns` or `monotonic_ns`,
when comparing to the EV Profiler recording's absolute decoded trace
clock (origin plus a relative query endpoint). An approximate wall time
within this known capture is:

```text
anchor wall time + (decoded point time - anchor trace time)
```

For example, the bundled second FlightRecorder snapshot returned these
two anchors; the native `go tool trace -d=wire` and `-d=parsed` reports
agree with all components:

| Sync index | Trace ns | Monotonic ns | Wall seconds + fractional ns |
| ---: | ---: | ---: | --- |
| 1 | 11491378729117120 | 11491378729117103 | 1798825571 + 801724451 ns |
| 2 | 11491379079247168 | 11491379079247176 | 1798825572 + 151854526 ns |

This trace's first CPU observation is at 11491378735007104 ns, about
5.89 ms after the first anchor on the decoded trace clock. Approximate
wall time from that anchor is 1798825571 seconds + 807614435 ns.
A co-captured pprof reported capture start 1798825571801949986 Unix ns,
about 5.66 ms before that estimated observation. The pprof start is
the profile's recorded header, not an individual sample time. The
anchor's wall progression between snapshots differs from the decoded
trace progression by 27 ns. These values illustrate how to reason about
an independently known co-capture, not nanosecond timing accuracy or a
promise of simultaneous readings.

Wall clocks can move, the trace reader can normalize timestamps, and
separate recordings can overlap or represent different processes and
machines. Preserve multiple anchors rather than treating any of them
as a global offset; match the process/build/capture identity separately.
The catalog is advisory JSON, not an EV Profiler measurement format; it
does not assert or change sample weights or establish causal overlap.
Review or omit it before sharing, as it contains actual capture clock
values.

## Limits

The input is bounded to 256 MiB and the catalog to 8,192 observed
anchors. The native reader also uses memory; these limits are not a
process RSS guarantee. If the reader detects invalid or truncated input,
returns EOF before stream exhaustion, the input exceeds its byte limit,
too many anchors are present, or a decoded
wall time is outside UTC years 1–9999, no catalog is written. A supported
trace with no recorded snapshots yields an empty array, not an inferred
clock. Older formats may lack the anchor entirely.

Benchmark the saved fixtures, optionally adding an owned larger trace:

```sh
EV_GO_CLOCK_TRACE=/path/to/owned.trace go -C tools/go-trace test ./clocks \
  -run '^$' -bench BenchmarkClockCatalog -benchmem -count=5
```

This measures offline catalog decoding, not instrumentation overhead.
