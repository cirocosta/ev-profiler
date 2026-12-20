# A Chrome trace

`node.trace.json` is what Node 24.23 wrote for `workload.js` on macOS
(arm64):

```
node --trace-event-categories 'v8,node.perf,node.fs.sync,v8.gc' \
  --trace-event-file-pattern node.trace.json workload.js
```

Nothing was changed by hand. It holds 281 events on one thread:
complete events (`X`) of V8, begin and end pairs (`B`, `E`) of the
synchronous file calls and of the garbage collector, and metadata
(`M`). Every event has a length, so the file gives 153 spans and no
mark. Collections nest: a `MinorGC` pair holds a `V8.GCScavenger`
complete event. Twice V8 deoptimizes inside a deoptimization, so the
six `V8.DeoptimizeCode` spans are four occurrences: a span inside
another span of the same name is not counted again.

`node.own.txt` is the time of its own that each name has, as `own.py`
counts it with the JSON parser of the Python standard library. The test
compares the decoder with it.

Not in this file: async events, flow events, counters, samples
(`Profile`, `ProfileChunk`) and spans that cross. Those are covered by
written cases only, until a trace of a browser is added.
