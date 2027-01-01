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
