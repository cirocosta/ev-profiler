# Go trace CPU sample observations (experiment)

Go's execution trace can contain recorded CPU stack sample events when
CPU profiling is active. Unlike region duration, these are point
observations, with a recorded timestamp and execution context. The Go
reader explicitly describes them as best-effort annotations; they are not
exact CPU intervals or a reconstruction of scheduler state.

The proposed companion exporter reads an already saved, owned Go trace
and emits perf-script-compatible sample observations, without starting
profiling, opening executables, or fetching symbol information. The
original region/interval converter remains unchanged. Track names will
identify the Go trace context; the event name is distinct from perf
counter events.

See the [Go trace event contract](https://go.dev/src/internal/trace/event.go)
and [native test of trace/CPU co-capture](https://go.dev/src/internal/trace/trace_test.go).
