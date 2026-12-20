# Chrome import: Trace Event JSON and V8 CPU profiles

This spec covers three inputs that share code and rules:

1. Trace Event JSON (rules `TRACE-n`), with the conversion of nested
   durations into exclusive intervals (rules `SPANS-n`).
2. V8 CPU profiles, as a standalone `.cpuprofile` file or embedded in a trace
   (rules `CPUPROFILE-n`).
3. The draw trace written by the ev-ui toolkit, which is a Trace Event file
   whose dispatch markers carry frame arguments (rules `DRAW-n`).

Read `import-json.md` first. It defines how the decoder is selected, how
numbers are converted (JSON-21 to JSON-26), the error forms (JSON-27 to
JSON-31) and the model assumptions (MODEL-n).

Labels in this spec contain the separator ` · `: a space, U+00B7 MIDDLE DOT,
a space. It is written literally in the examples.

## 1. Trace Event JSON

### 1.1 Recognition and forms

- **TRACE-1** Array form: the document is a JSON array. Every element is an
  event.
- **TRACE-2** Object form: the document is an object with a `traceEvents`
  member. Its value must be an array of events. All other top-level members
  are ignored, including `displayTimeUnit`, `metadata`, `stackFrames` and
  `samples`.
- **TRACE-3** The two forms decode identically. The profile source label is
  `Chrome Trace`.
- **TRACE-4** A `traceEvents` value that is not an array is a positional
  error for `Chrome trace events`.
- **TRACE-5** An empty event array, or one that yields no record and no
  mark, fails with the model error "no supported samples, intervals or
  markers in this profile" (MODEL-12). Notes collected so far are lost.
  Example: `{"traceEvents":[{"ph":"C","ts":0}]}` is rejected.

### 1.2 Event members

Each event is a JSON object. Unknown members are skipped.

- **TRACE-6** These members are read:

  | Member | Required | Type | Default | Use |
  | --- | --- | --- | --- | --- |
  | `ph` | yes, on every event | string of exactly one character | none | phase, TRACE-9 |
  | `pid` | no | JSON integer, signed 64-bit | 0 | process id |
  | `tid` | no | JSON integer, signed 64-bit | 0 | thread id |
  | `name` | no | string | empty | event name |
  | `cat` | no | string | empty | category, becomes the symbol detail |
  | `ts` | per phase | number, microseconds | none | timestamp |
  | `dur` | for `X` | number, microseconds | none | duration |
  | `id` | for `Profile` and `ProfileChunk` | string or unsigned integer | none | CPU profile id |
  | `args` | per use | object | none | metadata name, CPU profile data, draw arguments |

- **TRACE-7** Type tolerance. `pid` and `tid` must be JSON integers. A
  string, a fraction, or `null` is a positional error. `name` and `cat` must
  be strings. `null` is a positional error. `ts`, `dur`, `id` and `args` may
  be `null`, which means absent. They are validated only when a rule uses
  them, so an unsupported event may carry any value there.
- **TRACE-8** A missing `ph`, or a `ph` that is not a one-character string
  (empty, longer, or not a string), is a positional error and rejects the
  whole file.

These members are never read: `tts`, `tdur`, `s` (instant scope), `id2`,
`bp`, `sf`, `stack`, `cname`, and `dur` on anything but `X`.

### 1.3 Phases

- **TRACE-9** Each event is classified by `ph` and `name`. The first
  matching row applies.

  | Order | `ph` | `name` | Treatment |
  | --- | --- | --- | --- |
  | 1 | `M` | `thread_name` or `process_name` | naming metadata, TRACE-18 |
  | 1 | `M` | anything else | ignored, not counted |
  | 2 | `P` | `Profile` | header of a chunked CPU profile, TRACE-30 |
  | 2 | `P` | `ProfileChunk` | chunk of a chunked CPU profile, TRACE-30 |
  | 3 | `P`, `X` or `I` | `CpuProfile` | a whole CPU profile in one event, TRACE-36 |
  | 4 | `X` | any other | complete duration, TRACE-22 |
  | 5 | `B` | any | begin of a duration, TRACE-23 |
  | 5 | `E` | any | end of a duration, TRACE-23 |
  | 5 | `i`, `I`, `R` | any | instant, becomes a mark, TRACE-25 |
  | 6 | anything else | any | unsupported, counted, TRACE-38 |

- **TRACE-10** Row 6 includes the async phases (`b`, `n`, `e`, and legacy
  `S`, `T`, `p`, `F`), flow phases (`s`, `t`, `f`), counters (`C`), object
  phases (`N`, `O`, `D`), sample events (`P` with any name not listed above),
  memory dumps, clock sync and context events. Their `ts` is not read.
- **TRACE-11** Phase letters are case-sensitive. `i` and `I` are both
  instants. `b` and `e` are not `B` and `E`. An event named `CpuProfile` with
  phase `i` (lower case) is an ordinary instant.
- **TRACE-12** Every element of the array counts as one event, whatever its
  phase. An event's file order is its 1-based position in the array. File
  order breaks ties (TRACE-23, SPANS-2).

### 1.4 Time

- **TRACE-13** `ts` and `dur` are microseconds. `displayTimeUnit` does not
  change that. Fractions are allowed. The model unit is nanoseconds.
- **TRACE-14** A point timestamp is `ts` times 1000, rounded half up to a
  whole nanosecond (JSON-22). This applies to `B`, `E`, instants, and the
  `ts` of the CPU profile events.
- **TRACE-15** For an `X` event the start is `ts` rounded as in TRACE-14.
  The end is the exact decimal sum `ts + dur`, times 1000, then rounded half
  up. The duration is never rounded on its own. Adjacent events therefore
  share one rounded boundary.

  ```json
  [{"ph":"X","name":"first","ts":1.2346,"dur":1.5006},
   {"ph":"X","name":"second","ts":2.7352,"dur":1}]
  ```

  Result: one track. Origin 1235 ns. `first` is at 0 with weight 1500.
  `second` is at 1500 with weight 1000. Track total 2500. No overlap track
  and no note. (Rounding `dur` alone would give `first` 1501 ns and make the
  two events cross by 1 ns.)
- **TRACE-16** `ts` and `dur` must be non-negative numbers, and every
  resulting nanosecond value, including the end of an `X`, must fit in an
  unsigned 64-bit integer. Otherwise the file is rejected: "invalid or
  overflowing Chrome timestamp or duration". Rejected examples:
  `{"ph":"I","ts":-1}`, `{"ph":"I","ts":1e200}`,
  `{"ph":"X","ts":10,"dur":-5}`,
  `{"ph":"X","ts":18446744073709551,"dur":1}` (the start fits, the end does
  not).
- **TRACE-17** `tts` and `tdur` (thread clock) are never used, not even when
  `ts` or `dur` is missing. An `X` with `tdur` but no `dur` is rejected by
  TRACE-22.

### 1.5 Threads and names

- **TRACE-18** A thread is the pair (`pid`, `tid`). Events without them
  belong to thread (0, 0).
- **TRACE-19** Naming metadata. An `M` event named `thread_name` names the
  thread (`pid`, `tid`). An `M` event named `process_name` names the process
  `pid`; its `tid` is ignored. The name is `args.name`.
  - No `args`, no `args.name`, `args.name` null, or a name that is empty or
    only whitespace: the event is ignored.
  - `args` present but not an object, or `args.name` not a string:
    positional error for `Chrome thread metadata`.
  - A name longer than 4,096 bytes: rejected, "Chrome thread or process name
    too long".
  - A later event for the same thread or process replaces the earlier name.
  - Metadata applies to the whole file, wherever it appears. It does not
    need `ts`.
- **TRACE-20** The label of a thread is
  `<thread name> <tid> · <process name> <pid>`. A thread without a name uses
  `Thread`. A process without a name uses `Process`. The ids are always
  included, in decimal.

  | Metadata | Label of thread pid 1, tid 2 |
  | --- | --- |
  | none | `Thread 2 · Process 1` |
  | thread `Main` | `Main 2 · Process 1` |
  | thread `Main`, process `Renderer` | `Main 2 · Renderer 1` |

- **TRACE-21** A metadata event alone creates no track.

### 1.6 Durations and marks

- **TRACE-22** `X` needs `ts` and `dur`. Missing `ts`: "missing Chrome event
  ts". Missing `dur`: "missing Chrome X event dur". If the rounded start and
  end differ, the event is a span from start to end. If they are equal
  (including `dur` 0 and durations that round away) it is a mark at that
  tick, with the event's symbol, and no note is written.
- **TRACE-23** `B` and `E` need `ts` ("missing Chrome event ts"). They are
  paired per thread after the whole file is read:
  1. Order the thread's `B` and `E` events by timestamp, then by file order.
  2. Walk them. A `B` is pushed on a stack. An `E` closes the most recently
     pushed open `B`.
  3. A closed pair is a span from the `B` time to the `E` time with the
     symbol of the `B`. Its file order is that of the `B`. If both times are
     equal it is a mark instead.
  4. An `E` with nothing open is unpaired. Each `B` still open at the end is
     unpaired.
  The `name`, `cat` and `args` of an `E` are not read. An `E` closes the
  innermost open `B` even if the producer meant another one.
- **TRACE-24** Unpaired `B` and `E` events produce nothing. Their total over
  all threads is reported in a note (TRACE-38).
- **TRACE-25** `i`, `I` and `R` need `ts`. Each is a mark at its timestamp
  with the event's symbol. The scope member `s` is ignored: a global or
  process instant is a mark on the thread named by its `pid` and `tid`.
- **TRACE-26** The symbol of a span or mark has name = the event `name` and
  detail = the event `cat`, both verbatim. If the name is empty or only
  whitespace the name is `(unnamed)`. `args` never contributes. Two events
  with the same name and category are the same symbol.
- **TRACE-27** Marks of a thread go on the thread's main track (SPANS-8),
  never on an overlap track. They are added in this order: marks from `X`
  and instant events in file order, then marks from zero-length `B`/`E`
  pairs. The model sorts them by time and keeps this order for equal times.

### 1.7 Tracks and clock

- **TRACE-28** Tracks appear in this order:
  1. One group per thread that has at least one span or mark, threads
     ordered by `pid` ascending, then `tid` ascending (numeric, signed). In
     each group the main track comes first, then its overlap tracks in the
     order they were created (SPANS-8).
  2. One track per chunked CPU profile that produced samples, ordered by
     `pid` ascending, then by the raw JSON text of the id, compared as bytes.
  3. One track per `CpuProfile` event that produced samples, in file order.
  A thread whose events were all unpaired gets no track.
- **TRACE-29** Thread tracks have kind `intervals` and unit `time`. A record
  is (start, exclusive nanoseconds, call path), see section 2. The profile
  clock origin is the earliest span start, mark or CPU sample in the file
  (MODEL-9). Example: in TRACE-15 the origin is 1235. All processes share one
  clock.

### 1.8 CPU profiles inside a trace

The CPU profile content and its rules are in section 3. These rules say how
the trace events feed it.

- **TRACE-30** Chunked form. A `P` event named `Profile` is a header. `P`
  events named `ProfileChunk` are chunks. Header and chunks belong together
  when they have the same `pid` and the same `id`. `tid` is not part of the
  key. Ids are compared by their raw JSON text, so `1` and `"1"` are
  different profiles.
- **TRACE-31** The `id` is required ("missing Chrome CPU profile id"). It
  must be a JSON string or an unsigned 64-bit integer, and its raw text must
  be at most 256 bytes ("invalid Chrome CPU profile id"). Both events need
  `ts`. A chunk needs `args` ("missing ProfileChunk args"). Two headers with
  the same key reject the file: "duplicate Chrome CPU profile id".
- **TRACE-32** The header alone supplies the owner thread and the start
  time. The owner is the header's (`pid`, `tid`). The start is the header's
  `ts` on the trace clock. `args.data.startTime` of the header and any
  `startTime` or `endTime` inside chunks are ignored. Chunks are usually
  written from another thread; their `tid` is ignored.
- **TRACE-33** Chunks are applied in order of their `ts`. Equal `ts` keeps
  file order. Their position in the file relative to the header does not
  matter. Each chunk's `args` must be an object with a `data` object
  (positional error for `CPU profile chunk` otherwise). `data.cpuProfile` is
  optional and may hold `nodes` and `samples`. Time deltas are taken from
  `data.timeDeltas`, or from `data.cpuProfile.timeDeltas` if the first is
  absent. A chunk with neither nodes nor samples is allowed and adds nothing.
- **TRACE-34** The track is named `<owner thread label> · CPU <id>`. A
  string id is shown without its quotes, otherwise unchanged. Example:
  `Main 1 · Process 7 · CPU 0x1`.
- **TRACE-35** A profile id with chunks but no header, and a profile that
  ends with no samples and no positive hit count, produce no track. Each
  counts as one incomplete profile in a note (TRACE-38). The chunks of a
  headerless profile are not decoded, so errors inside them do not surface.
- **TRACE-36** Single-event form. An event named `CpuProfile` with phase
  `P`, `X` or `I` carries a whole profile. It needs `ts` and `args`
  ("missing CpuProfile args"). `args.data` is read as a chunk is in
  TRACE-33, and `data.cpuProfile` may also hold `startTime` and `endTime`.
  The profile start is `cpuProfile.startTime` if present, otherwise the
  event's `ts`. The track is named `<thread label> · CPU`. The event itself
  is not a span, even with phase `X` and a `dur`. If it yields no samples it
  counts as an incomplete profile.

  ```json
  [{"ph":"I","name":"record","ts":0},
   {"ph":"X","name":"CpuProfile","ts":20,"dur":30,"args":{"data":{"cpuProfile":{
     "nodes":[{"id":1,"callFrame":{"functionName":"inner"}}],
     "startTime":20,"endTime":50,"samples":[1],"timeDeltas":[12]}}}}]
  ```

  Result: track 0 `Thread 0 · Process 0` has one mark at 0 and total 0.
  Track 1 `Thread 0 · Process 0 · CPU` has one sample at 32,000 ns, total 1.
- **TRACE-37** Example of the chunked form, pinned by a test. Chunks out of
  order, written from other threads, a signed delta, and two processes that
  reuse an id:

  ```json
  [{"ph":"X","pid":7,"tid":1,"ts":100,"dur":100,"name":"task"},
   {"ph":"M","pid":7,"tid":1,"name":"thread_name","args":{"name":"Main"}},
   {"ph":"P","pid":7,"tid":9,"id":"0x1","ts":250,"name":"ProfileChunk",
    "args":{"data":{"cpuProfile":{"samples":[5,5]},"timeDeltas":[8,-2]}}},
   {"ph":"P","pid":7,"tid":1,"id":"0x1","ts":110,"name":"Profile",
    "args":{"data":{"startTime":90000}}},
   {"ph":"P","pid":7,"tid":8,"id":"0x1","ts":150,"name":"ProfileChunk",
    "args":{"data":{"cpuProfile":{"nodes":[
      {"id":5,"parent":1,"callFrame":{"functionName":"draw"}},
      {"id":1,"callFrame":{"functionName":"frame"}}],"samples":[1]},
      "timeDeltas":[2]}}},
   {"ph":"P","pid":7,"tid":1,"id":"0x1","ts":260,"name":"ProfileChunk",
    "args":{"data":{"endTime":91000}}},
   {"ph":"P","pid":8,"tid":1,"id":"0x1","ts":130,"name":"Profile"},
   {"ph":"P","pid":8,"tid":9,"id":"0x1","ts":200,"name":"ProfileChunk",
    "args":{"data":{"cpuProfile":{"nodes":[
      {"id":1,"callFrame":{"functionName":"worker"}}],"samples":[1]},
      "timeDeltas":[1]}}}]
  ```

  Result: three tracks. Origin 100,000 ns.
  - Track 0 `Main 1 · Process 7`: the `task` span.
  - Track 1 `Main 1 · Process 7 · CPU 0x1`: kind `points`, total 3. Chunks
    apply in `ts` order 150, 250, 260. Running deltas 2, 10, 8 microseconds
    after the header `ts` 110 give samples at 112, 120 and 118. Sorted and
    made relative: 12,000, 18,000, 20,000 ns. The last has path
    `frame > draw`. The `startTime` 90000 and `endTime` 91000 are ignored.
  - Track 2 `Thread 1 · Process 8 · CPU 0x1`: one sample at 31,000 ns, path
    `worker`.

### 1.9 Notes

- **TRACE-38** Notes are added when their count is not zero, in this order
  and with these texts. `N` is the count.

  | Order | Text | Counts |
  | --- | --- | --- |
  | 1 | see DRAW-9 | draw table skipped |
  | 2 | `Skipped events with unsupported phases (N)` | events of TRACE-9 row 6 |
  | 3 | `Skipped unpaired B/E events (N)` | TRACE-24, all threads |
  | 4 | `Additional tracks for crossing durations (N)` | overlap tracks, all threads (SPANS-8) |
  | 5 | `Skipped incomplete or empty CPU profiles (N)` | TRACE-35, TRACE-36 |

  Example, pinned by a test:

  ```json
  [{"ph":"i","ts":1700000000123456.001,"name":"first"},
   {"ph":"I","ts":1700000000123456.002,"name":"next","args":{"data":3}},
   {"ph":"X","ts":1700000000123456.003,"name":"zero","dur":0},
   {"ph":"R","ts":1.700000000123456004e15,"name":"mark"},
   {"ph":"E","ts":2},
   {"ph":"B","ts":3,"name":"unfinished"},
   {"ph":"b","ts":1},{"ph":"e","ts":2},{"ph":"C","ts":5},
   {"ph":"P","name":"ProfileChunk","id":"0x5","ts":1,"args":{"data":{}}}]
  ```

  Result: one track with total 0, no records, and four marks at 0, 1, 2 and
  3 ns named `first`, `next`, `zero`, `mark`. Origin 1700000000123456001. The
  unpaired `E` at 2 and `B` at 3 do not move the origin. Notes: unsupported
  phases (3), unpaired B/E events (2), incomplete or empty CPU profiles (1).

### 1.10 Limits

- **TRACE-39**

  | Limit | Value | Old message |
  | --- | --- | --- |
  | events in the array, every phase counted | 4,000,000 | "too many Chrome trace events" |
  | named threads + named processes | 16,384 | "too much Chrome thread metadata" |
  | threads with `X`, `B`, `E` or instant events + CPU profile ids + `CpuProfile` events | 16,384 | "too many Chrome threads or CPU profiles" |
  | bytes in a thread or process name | 4,096 | "Chrome thread or process name too long" |
  | bytes in the raw text of a CPU profile id | 256 | "invalid Chrome CPU profile id" |

  The model limits of MODEL-17 also apply. In particular nesting deeper than
  1,024 spans fails with the depth message, and more than 8,192 tracks fails
  although 16,384 threads are allowed here.

### 1.11 Rejections

- **TRACE-40** The file is rejected in these cases. "Tells the user" is the
  required content of the message.

  | Cause | Old message | Tells the user |
  | --- | --- | --- |
  | syntax error, missing or bad `ph`, wrong type for `pid`, `tid`, `name`, `cat` | `invalid Chrome trace events at line L, column C` | where the trace is malformed |
  | bad `args` of naming metadata | `invalid Chrome thread metadata at line L, column C` | metadata is malformed |
  | needed `ts` absent | "missing Chrome event ts" | an event has no timestamp |
  | `X` without `dur` | "missing Chrome X event dur" | a complete event has no duration |
  | negative, non-numeric or too large `ts`, `dur`, `startTime`, `endTime` | "invalid or overflowing Chrome timestamp or duration" | a time is not representable |
  | TRACE-31 causes | as listed there | which part of the CPU profile event is wrong |
  | limits | TRACE-39 | which limit was exceeded |
  | nothing usable | MODEL-12 message | no supported content |
  | CPU profile content | CPUPROFILE-22 | see there |

## 2. Durations to exclusive intervals

A thread's spans (from `X` events and `B`/`E` pairs, each with start < end)
overlap freely in the input. The model wants records that do not overlap on a
track, each with the path of enclosing spans. This section defines the
conversion.

- **SPANS-1** Spans are processed per thread. Spans of different threads
  never interact.
- **SPANS-2** Order. Spans are taken by start ascending, then end descending,
  then file order ascending. This order decides nesting:
  - equal starts: the longer span is the parent;
  - equal starts and equal ends: the span earlier in the file is the parent.
    For `B`/`E` pairs "earlier" means the earlier `B`.
- **SPANS-3** Nesting. A span is a child of an open span when it starts at
  or after the parent's start and ends at or before the parent's end. A
  child that ends exactly at its parent's end is still a child.
- **SPANS-4** Touching. A span that starts exactly where another ends is not
  its child. The earlier span is closed first.
- **SPANS-5** Exclusive billing. At every instant the innermost open span on
  a track owns the time. Each maximal stretch owned by one span becomes one
  record: time = stretch start, weight = stretch length in ns, path = the
  open spans from outermost to innermost. A span interrupted by children
  yields several records. A span with no time of its own yields none but
  still appears in its children's paths. The importer gives each span
  whole to the model, which keeps it and derives these records (model,
  SPAN-1 to SPAN-4); the rule says what they are.
- **SPANS-6** Time with no open span yields no record. Gaps stay empty.
- **SPANS-7** The same symbol nested in itself gives a longer path
  (MODEL-4). It is not merged.
- **SPANS-8** Crossing. A span that starts inside an open span and ends
  after it cannot nest. It is placed on another track of the same thread.
  The first track of a thread is its main track, named with the thread label
  (TRACE-20). Additional tracks are named `<thread label> · overlap <k>`,
  `k` = 1, 2, ... in order of creation. They have kind `intervals`, unit
  `time`. The span that sorts later (SPANS-2) is the one that moves.
- **SPANS-9** Placement. Each span, in the order of SPANS-2, is placed as
  follows. First, on every track, spans that end at or before the new span's
  start are closed. Then:
  1. Among all tracks whose innermost open span ends at or after the new
     span's end, choose the one whose innermost open span ends earliest. On a
     tie choose the lowest track (main first, then overlap 1, ...). The new
     span becomes a child of that innermost span.
  2. Otherwise choose the lowest track with nothing open. The span starts a
     new root there.
  3. Otherwise create a new overlap track and start a new root there.
  Step 1 before step 2 means a span nests under an enclosing span on an
  overlap track even when the main track is idle.
- **SPANS-10** A span placed on an overlap track is a root there. Its path
  does not include spans of other tracks, even ones that contain it in time.
  Its own children follow it onto that track by SPANS-9.
- **SPANS-11** Conservation. For every span, the weights of all records
  whose path includes that span's node sum to exactly end minus start. The
  old test checks this on 128 `X` events with `ts = id*19 mod 41` and
  `dur = (id*7 mod 23) + 1` microseconds, each with a unique name: for every
  event the sum over all tracks of the weights of records whose path contains
  its symbol equals `dur * 1000`.
- **SPANS-12** The conversion must stay near `n log n` in the number of
  spans, including when every span crosses every other. Finding a track for
  a span must not scan all tracks.
- **SPANS-13** The number of overlap tracks created, over all threads, is
  reported by the note of TRACE-38 row 4.

Example 1, nested durations, mixed `X` and `B`/`E`, out of file order,
pinned by a test:

```json
{"displayTimeUnit":"ns","traceEvents":[
 {"pid":1,"tid":2,"ph":"E","ts":109},
 {"pid":1,"tid":2,"ph":"X","name":"paint","ts":104,"dur":3,"cat":"ui"},
 {"pid":1,"tid":2,"ph":"B","name":"draw","ts":102},
 {"pid":1,"tid":2,"ph":"X","name":"frame","ts":100,"dur":10,"tdur":1},
 {"pid":2,"tid":2,"ph":"X","name":"other","ts":103,"dur":1},
 {"pid":1,"tid":2,"ph":"M","name":"thread_name","args":{"name":"Main"}},
 {"pid":1,"ph":"M","name":"process_name","args":{"name":"Renderer"}}]}
```

Result: no notes, two tracks, origin 100,000 ns.

Track 0 `Main 2 · Renderer 1`, `intervals`, `time`, total 10,000:

| Time (ns) | Weight (ns) | Path |
| --- | --- | --- |
| 0 | 2000 | `frame` |
| 2000 | 2000 | `frame > draw` |
| 4000 | 3000 | `frame > draw > paint` |
| 7000 | 2000 | `frame > draw` |
| 9000 | 1000 | `frame` |

The symbol `paint` has detail `ui`. `displayTimeUnit` and `tdur` change
nothing. The process name applies although its event has no `tid`.

Track 1 `Thread 2 · Process 2`: one record at 3000.

Example 2, equal boundaries and a crossing span, pinned by a test:

```json
[{"ph":"B","ts":1,"name":"outer"},
 {"ph":"B","ts":1,"name":"inner"},
 {"ph":"E","ts":11},
 {"ph":"E","ts":11},
 {"ph":"X","name":"crossing","ts":5,"dur":10},
 {"ph":"X","name":"child","ts":12,"dur":1},
 {"ph":"X","name":"later","ts":30,"dur":5}]
```

Result: origin 1000 ns, two tracks, first note contains "crossing"
(`Additional tracks for crossing durations (1)`).

| Track | Time (ns) | Weight (ns) | Path |
| --- | --- | --- | --- |
| 0 `Thread 0 · Process 0` | 0 | 10000 | `outer > inner` |
| 0 | 29000 | 5000 | `later` |
| 1 `Thread 0 · Process 0 · overlap 1` | 4000 | 7000 | `crossing` |
| 1 | 11000 | 1000 | `crossing > child` |
| 1 | 12000 | 2000 | `crossing` |

Track totals: 15,000 and 10,000. Points to note: `outer` and `inner` have
the same start and end, and the earlier `B` is the parent. `outer` has no
time of its own and no record. `crossing` starts inside `outer > inner` and
ends after it, so it moves. `child` nests under `crossing` on the overlap
track although the main track is idle at that time (SPANS-9). `later` goes
back to the main track.

## 3. V8 CPU profiles

A V8 CPU profile is a tree of call frames plus a list of samples. Each
sample names the tree node that was on top of the stack. It has no duration.

The same rules decode the standalone `.cpuprofile` file and the profiles
embedded in a trace (TRACE-30 to TRACE-36). Differences are stated.

### 3.1 Standalone file

- **CPUPROFILE-1** A top-level object with a `nodes` member is a
  `.cpuprofile` (JSON-9 row 2). The source label is `Chrome CPU`. It yields
  one track named `JavaScript`.
- **CPUPROFILE-2** Top-level members read: `nodes`, `samples`, `timeDeltas`,
  `startTime`, `endTime`. All are optional once the file is recognized, and
  `null` means absent. Anything else is ignored.
- **CPUPROFILE-3** If the profile ends with no samples and no positive hit
  count, the file is rejected: "CPU profile has no samples or positive hit
  counts". (Inside a trace the same case is only a note, TRACE-35.)

### 3.2 Nodes

- **CPUPROFILE-4** `nodes` is an array of objects with these members:

  | Member | Required | Type | Default | Use |
  | --- | --- | --- | --- | --- |
  | `id` | yes | integer 0 to 4,294,967,295 | none | node identity |
  | `callFrame` | yes | object | none | symbol, CPUPROFILE-6 |
  | `children` | no | array of node ids, or `null` | none | child links (file form) |
  | `parent` | no | node id, or `null` | none | parent link (chunk form) |
  | `hitCount` | no | unsigned 64-bit integer | 0 | used only without samples |

  `positionTicks`, `deoptReason` and other members are ignored. Line-level
  tick data is not used.
- **CPUPROFILE-5** Ids may be sparse and nodes may come in any order. A
  child or parent may be declared before or after the node it refers to. In
  the chunk form nodes accumulate over all chunks before links are resolved.
- **CPUPROFILE-6** `callFrame` members and the symbol they produce:

  | Member | Required | Type |
  | --- | --- | --- |
  | `functionName` | yes | string |
  | `url` | no | string, default empty; `null` is an error |
  | `lineNumber` | no | signed 32-bit integer or `null` |
  | `columnNumber` | no | signed 32-bit integer or `null` |
  | `scriptId` | no | any JSON value or `null` |

  Symbol name: `functionName`, or `(anonymous)` if it is empty or only
  whitespace. Symbol detail is built in this order:
  1. Start with `url`.
  2. If `url` is empty and `scriptId` is present and is not `0`, `"0"` or
     `""`: use `script <id>`, the id without quotes.
  3. If `lineNumber` is 0 or more: append `:<line+1>` when the detail is not
     empty, otherwise the detail is `line <line+1>`.
  4. If step 3 applied and `columnNumber` is 0 or more: append `:<column+1>`.
  Line and column are zero-based in the file and one-based in the detail. A
  value of -1 means "not available". A column without a line is dropped.

  | `callFrame` | Name | Detail |
  | --- | --- | --- |
  | `{"functionName":"visit","url":"app.js","lineNumber":1,"columnNumber":0}` | `visit` | `app.js:2:1` |
  | `{"functionName":"(root)","lineNumber":-1,"columnNumber":-1}` | `(root)` | empty |
  | `{"functionName":"","scriptId":"42"}` | `(anonymous)` | `script 42` |
  | `{"functionName":"f","scriptId":"7","lineNumber":3}` | `f` | `script 7:4` |
  | `{"functionName":"f","lineNumber":5}` | `f` | `line 6` |

- **CPUPROFILE-7** V8's synthetic frames `(root)`, `(program)`, `(idle)` and
  `(garbage collector)` get no special treatment. They are ordinary symbols.
  `(root)` is the first element of every path. Idle samples are counted like
  any other.
- **CPUPROFILE-8** Tree rules:
  - Each node has at most one parent. A node named in another node's
    `children` and carrying a `parent` member is fine when both name the same
    node. Different parents reject the file: "CPU node has multiple parents".
  - A link to an id that no node has: "missing CPU node reference".
  - A node that is its own ancestor: "cycle in CPU profile tree". Example:
    `{"id":1,"parent":1,...}`.
  - More than one node without a parent: "disconnected CPU profile nodes".
  - Two nodes with the same id: "duplicate CPU node id".
  - A path longer than 1,024 nodes: rejected with a message that says the
    nesting is too deep. The old code uses "CPU profile nesting too deep" or
    the model's depth message, depending on node order. A chain of exactly
    1,024 is accepted, in any node order, without deep recursion.
- **CPUPROFILE-9** The call path of a node is the list of symbols from the
  root node down to it. Recursion is kept (MODEL-4). Two nodes with equal
  symbol paths share one model path.

### 3.3 Samples and time

- **CPUPROFILE-10** `samples` is an array of node ids (integers as in
  CPUPROFILE-4). An id with no node rejects the file: "missing CPU node
  reference". This is checked in every mode.
- **CPUPROFILE-11** `timeDeltas` is an array of signed 64-bit JSON integers
  in microseconds, one per sample. A fraction is a positional error. The
  count must equal the number of samples, checked per chunk in the chunk
  form: "CPU timeDeltas do not match samples". An empty `timeDeltas` with no
  samples is fine. In the chunk form, all chunks that carry samples must
  agree on whether they carry deltas, else the same message.
- **CPUPROFILE-12** `startTime` and `endTime` are microseconds, converted as
  in TRACE-14 and validated as in TRACE-16. `endTime` before `startTime`
  rejects the file: "CPU profile endTime precedes startTime". They are read
  only for the standalone file and the single-event form. A standalone file
  without `startTime` starts at 0.
- **CPUPROFILE-13** Sample time. A running sum starts at 0 and adds each
  delta times 1000 (nanoseconds). The sum continues across chunks. Sample `k`
  is at start + sum after delta `k`. So the first delta is the offset of the
  first sample from the start.
- **CPUPROFILE-14** Deltas may be negative. V8 can record samples slightly
  out of order. The running sum must never go below 0, not even between two
  samples, and must not overflow. The sample time must not overflow, and if
  `endTime` is known it must not be after `endTime` (equal is allowed).
  Otherwise: "CPU sample falls outside profile clock range". The old test
  for a chunk whose first delta is negative checks for the words "clock
  range".
- **CPUPROFILE-15** Samples are not required to be in time order. The model
  sorts them, keeping file order for equal times (MODEL-8).

### 3.4 Three modes

- **CPUPROFILE-16** Timed: there is at least one sample and there are time
  deltas. The track has kind `points`, unit `samples`. Each sample is one
  record: time from CPUPROFILE-13, weight 1, path of its node. `hitCount` is
  ignored.

  ```json
  {"nodes":[
    {"id":999999999,"callFrame":{"functionName":"visit","url":"app.js","lineNumber":1,"columnNumber":0},"hitCount":1},
    {"id":30,"callFrame":{"functionName":"visit","url":"app.js","lineNumber":1,"columnNumber":0},"children":[999999999]},
    {"id":4,"callFrame":{"functionName":"(root)","lineNumber":-1,"columnNumber":-1},"children":[30]}],
   "startTime":1700000000123456,"endTime":1700000000123556,
   "samples":[4,30,999999999,30],"timeDeltas":[10,25,-5,5]}
  ```

  Result: one `points`/`samples` track, total 4. The sums are 10, 35, 30, 35
  microseconds after the start. Sorted and made relative to the earliest
  sample, the record times are 0, 20,000, 25,000, 25,000 ns. The record at
  20,000 is the third sample and has path `(root) > visit > visit`, where
  both `visit` entries are the same symbol with detail `app.js:2:1`. The
  origin is the first sample (start + 10 microseconds), not `startTime`.
- **CPUPROFILE-17** Counted samples: there is at least one sample and no
  time deltas. The track has kind `aggregate`, unit `samples`. Each node
  gets a weight equal to the number of samples that name it. `hitCount` is
  ignored: it describes the same observations and must not be added.
- **CPUPROFILE-18** Hit counts: there are no samples. The track has kind
  `aggregate`, unit `samples`. Each node's weight is its `hitCount`.
- **CPUPROFILE-19** In the two aggregate modes there is one record per node
  with a positive weight, in the order the nodes appear in the file. Nodes
  with weight 0 give no record. `startTime` and `endTime` are validated but
  not used. If every weight is 0 the profile is empty (CPUPROFILE-3).

  ```json
  {"nodes":[
    {"id":1,"callFrame":{"functionName":"A"},"children":[2],"hitCount":2},
    {"id":2,"callFrame":{"functionName":"","scriptId":"42"},"hitCount":3}],
   "startTime":10,"endTime":20}
  ```

  Result: `aggregate`/`samples`, weights 2 then 3, second path
  `A > (anonymous)` with detail `script 42`. Adding `"samples":[2,2,1]` to
  the same file gives weights 1 then 2: the samples replace the hit counts.

### 3.5 Limits and rejections

- **CPUPROFILE-20**

  | Limit | Value | Old message |
  | --- | --- | --- |
  | nodes (all chunks together) | 2,000,000 | "too many CPU profile nodes" |
  | `children` links (all nodes together) | 2,000,000 | "too many CPU node links" |
  | samples (all chunks together) | 4,000,000 | "too many CPU profile samples" |
  | path length | 1,024 | CPUPROFILE-8 |

- **CPUPROFILE-21** Positional errors use these names: `CPU profile` (top
  level of the file), `CPU nodes` (a node or its `callFrame`), `CPU children`,
  `CPU samples`, `CPU timeDeltas`, `CPU profile chunk` (embedded `args`).
- **CPUPROFILE-22** Each of these inputs must be rejected, and no message
  may contain the function name. `N` is
  `{"id":1,"callFrame":{"functionName":"secret"}}`.

  | Input | Reason |
  | --- | --- |
  | `{"nodes":[]}` | empty, CPUPROFILE-3 |
  | `{"nodes":[N],"samples":[]}` | empty: no samples and no hit count |
  | `{"nodes":[N],"samples":[2]}` | sample names no node |
  | `{"nodes":[N,N],"samples":[1]}` | duplicate id |
  | `{"nodes":[N,{"id":2,"callFrame":{"functionName":"B"}}],"samples":[1]}` | two roots |
  | `{"nodes":[N],"samples":[1],"timeDeltas":[]}` | fewer deltas than samples |
  | `{"nodes":[N],"samples":[1],"timeDeltas":[1,2]}` | more deltas than samples |
  | `{"nodes":[N],"samples":[1],"timeDeltas":[-5]}` | running sum below 0 |
  | `{"nodes":[N],"samples":[1],"timeDeltas":[9223372036854775807]}` | delta overflows in nanoseconds |
  | `{"nodes":[N],"samples":[1],"timeDeltas":[10],"startTime":5,"endTime":7}` | sample after `endTime` |
  | `{"nodes":[N],"startTime":10,"endTime":1,"samples":[1]}` | end before start |
  | `{"nodes":[N],"startTime":18446744073709551615,"samples":[1]}` | start overflows in nanoseconds |
  | `{"nodes":[N],"samples":["secret"]}` | sample is not an integer |
  | `{"nodes":[{"id":1,"parent":1,"callFrame":{"functionName":"secret"}}],"samples":[1]}` | cycle |
  | `{"nodes":[{"id":1,"children":[2],"callFrame":{"functionName":"secret"}}],"samples":[1]}` | child names no node |

- **CPUPROFILE-23** Depth example. 1,024 nodes, each the `parent` of the
  next, listed deepest first, with one sample on the deepest: accepted, path
  length 1,024. One more level: rejected.

## 4. Toolkit draw trace

The ev-ui toolkit can write a Trace Event file that describes each frame it
drew. It is an ordinary trace and decodes by sections 1 and 2. In addition
its dispatch markers carry arguments from which the importer builds the
profile's draw table (MODEL-14).

### 4.1 What the writer produces

These are facts about the file. The importer does not require all of them.

- Object form. One event per line. Times are relative to the first draw's
  dispatch. Every `ts` and `dur` is decimal microseconds with exactly three
  decimals, so nanoseconds are exact.
- Metadata: process 1 is named `ev-ui`, thread 1 `UI thread`, thread 2
  `Display`. With a budget option, thread 3 is named
  `Age at display (<N.NNN refreshes)`.
- Thread 1, per draw, in this order in the file:
  1. An instant `{"ph":"i","s":"t","pid":1,"tid":1,"name":"<Kind> dispatch","ts":...,"args":{...}}`.
     `<Kind>` is `Clock`, `Immediate` or `Resize`.
  2. When the phases fit before the render call: an `X` span `frame` from the
     start of the build to the end of the render call, and inside it the
     `X` spans `build`, `layout`, `hash`, `paint`, back to back.
  3. An `X` span `render` for the render call, with counters in `args`
     (`draw_calls`, `instances`, `index_bytes`, `index_list_reused`,
     `slot_bytes`, `atlas_bytes`). It is omitted when its length is zero.
  4. Optional `X` spans inside `render`: `atlas upload`, `nextDrawable`,
     `command buffer`, `encode`, `commit`, `waitUntilScheduled`.
- Thread 2: one instant `presented` per distinct display time, and between
  consecutive display times an `X` span named `presentation interval` or
  `long presentation gap`.
- Thread 3, optional: `X` spans `Within budget` or `Over budget`.
- Arguments of a dispatch marker:

  | Member | Type | Meaning |
  | --- | --- | --- |
  | `target_ns` | signed integer | display time the frame aims at, ns from the trace origin |
  | `interval_ns` | unsigned integer | refresh interval, 0 for a synchronous flush |
  | `serial` | unsigned integer or `null` | submission identity, `null` when nothing was submitted |
  | `presented_ns` | signed integer or `null` | confirmed display time, ns from the trace origin |
  | `skipped` | boolean | the draw was skipped |
  | `dropped` | boolean | the system reported a drop |
  | `cause` | string | why the frame ran. Newer writers only |
  | `next` | string or `null` | kind of the request for the following frame, `null` when none. Newer writers only |
  | `input_ns` | unsigned integer | not read |
  | `annotations` | object | not read |

### 4.2 Reading the markers

- **DRAW-1** A dispatch marker is an event with phase `i` or `I` whose name
  ends with ` dispatch` (a space, then `dispatch`). It is also an ordinary
  mark by TRACE-25. Phase `R` is never a dispatch marker.
- **DRAW-2** The first dispatch marker in file order fixes the draw thread:
  its (`pid`, `tid`). This holds even if that marker fails DRAW-3.
- **DRAW-3** A dispatch marker is a row when all of these hold:
  - it is on the draw thread;
  - its `args` is an object with `target_ns` (signed 64-bit integer),
    `interval_ns` (unsigned 64-bit integer), `skipped` and `dropped`
    (booleans), all present and of that type;
  - `serial`, if present and not `null`, is an unsigned 64-bit integer, and
    `presented_ns`, if present and not `null`, is a signed 64-bit integer;
  - its timestamp in nanoseconds fits a signed 64-bit integer.
  Any other dispatch marker is a bare marker. Bare markers are counted. A
  bare marker never rejects the file.
- **DRAW-4** A row maps to a draw like this:

  | Draw field | Source |
  | --- | --- |
  | dispatch | the marker's `ts` in ns (TRACE-14) |
  | target | `target_ns` |
  | interval | `interval_ns` |
  | serial | `serial`, absent when `null` or missing |
  | presented | `presented_ns`, absent when `null` or missing |
  | skipped, dropped | the booleans |
  | asked for next frame | unknown when `cause` is missing or `null`. Otherwise true when `next` is present and not `null`, false when it is `null` or missing |
  | render end | DRAW-5 |

  The values of `cause` and `next` are not interpreted, only their presence.
- **DRAW-5** Render end. An `X` event named `render` on the draw thread sets
  the render end of the most recent row, in file order, when that row has
  none yet and the span starts at or after the row's dispatch. The render
  end is the span's rounded end. A `render` span seen before any row, or one
  that starts before the last row's dispatch, or a second `render` after the
  same marker, changes nothing. Only `X` events count, not `B`/`E` pairs.
  Bare markers do not take part: "most recent row" skips them.
- **DRAW-6** Rows keep file order. They are not sorted.
- **DRAW-7** If the file has no bare marker, the rows become the profile's
  draws. No rows means no draws.
- **DRAW-8** If the file has at least one bare marker and no row, the
  profile has no draws and no note. This is a trace from before the
  arguments existed. Example: `[{"ph":"i","ts":1,"name":"Clock dispatch"}]`
  gives one mark, no draws, no notes.
- **DRAW-9** If the file has at least one bare marker and at least one row,
  the profile has no draws and gets this note, where `N` is the number of
  bare markers:

  ```text
  Skipped the presentation table: dispatch markers without frame arguments or on another thread (N)
  ```

  The reason: a table with holes would report gaps that did not happen. The
  old test checks that the note contains "Skipped the presentation table".
  Example: two markers on one thread, the second without `interval_ns`, give
  no draws and this note with (1).
- **DRAW-10** Draw rows count against the model's record budget (MODEL-17)
  together with records and marks.
- **DRAW-11** Clock. `target_ns` and `presented_ns` are on the same clock as
  `ts` times 1000. When the profile is finished the profile origin (MODEL-9)
  is subtracted from dispatch, target, presented and render end. The origin
  is the earliest record or mark of the whole file, not the first marker. If
  the origin or a difference does not fit a signed 64-bit integer the import
  fails: "presentation clock range overflow".

  ```json
  [{"ph":"i","ts":1000.000,"name":"Clock dispatch","args":{"target_ns":17000000,
    "interval_ns":16666667,"serial":1,"presented_ns":18000000,
    "skipped":false,"dropped":false}},
   {"ph":"X","ts":1100.000,"dur":200,"name":"render"}]
  ```

  Result: origin 1,000,000 ns. One draw: dispatch 0, target 16,000,000,
  presented 17,000,000, render end 300,000, interval 16,666,667, serial 1,
  "asked for next frame" unknown.
- **DRAW-12** Round trip with the writer. A file written by the toolkit
  writer for the 13 draws below must import with 13 draws, no notes (the
  phase spans nest, so there is no overlap track), and a number of long
  display gaps computed from the draws equal to the number of
  `long presentation gap` spans in the file. The old test builds the file
  with the real writer. It needs the toolkit as a test dependency.

  Fixture. `I` = 16,666,667 ns. Draw `i` (0 to 12) is dispatched at `i * I`,
  except draw 12 at `14 * I`. Interval is `I`, except draw 9 (0) and draw 10
  (`2 * I`). Target is dispatch + interval. The build begins 10,000 ns after
  dispatch with phases of 20,000, 10,000, 5,000 and 30,000 ns. The render
  call runs from dispatch + 100,000 to dispatch + 300,000, except draw 3,
  whose render ends at dispatch + `I` + 1,000,000 (after its target, and
  around the whole of draw 4's frame span, which nests inside it). Every
  draw has a cause and asks for the next frame.

  | Draw | Serial | Presented at | Dropped | Skipped |
  | --- | --- | --- | --- | --- |
  | 0 | 1 | dispatch + 2 I | no | no |
  | 1 | 2 | dispatch + 2 I | no | no |
  | 2 | 3 | dispatch + 2 I | no | no |
  | 3 | 4 | dispatch + 3 I | no | no |
  | 4 | 5 | never | yes | no |
  | 5 | 6 | dispatch + 3 I | no | no |
  | 6 | none | never | no | yes |
  | 7 | 7 | dispatch + 2 I | no | no |
  | 8 | 8 | never | no | no |
  | 9 | 9 | dispatch + 1 I | no | no |
  | 10 | 10 | dispatch + 2 I | no | no |
  | 11 | 11 | dispatch + 1 I | no | no |
  | 12 | 12 | dispatch + 2 I | no | no |

  The old test also pins the text summary computed from these draws. The
  layout of that text belongs to the presentation spec. The numbers are a
  check on the import and are recorded here so they are not lost:

  ```text
  Presentation  |  13 draws, whole recording
  On time             7   shown at most 1.5 refreshes after target_ns
  Late                2   shown more than 1.5 refreshes after target_ns, longest run 2 (ended only by an on-time draw), worst 1 refresh late
  Dropped             1   dropped: true
  Missing             1   serial set, presented_ns null
  Unsubmitted         1   serial null or skipped: true
  No interval         1   shown, interval_ns 0: no refresh to judge by
  Not dispatched      2   no dispatch for target_ns at least one interval after the render end of a draw that asked
  Displayed           9   distinct presented_ns, long gaps 3 (next presented_ns at least 1.5 * interval_ns later, the largest nonzero interval_ns shown at either time)
  Behind target    p50 1.000   p95 2.000   max 2.000 refreshes   (presented_ns - target_ns) / interval_ns
  Age at display   p50 2.000   p95 3.000   max 3.000 refreshes   (presented_ns - 1000 * ts) / interval_ns

  Long gaps  |  next presented_ns at least 1.5 * interval_ns later, longest first, at most 10
      Start ms        End ms   Refreshes   Ended by
       200.000       266.667        2.00   serial 12, on time, render ended 16.367 ms before its target, 0 draws dispatched in between
        66.667       100.000        2.00   serial 4, 1 refresh late, render ended 1.000 ms after its target, 0 draws dispatched in between
       100.000       133.333        2.00   serial 6, 1 refresh late, render ended 16.367 ms before its target, 1 draw dispatched in between
  ```

  Two more facts pinned by the old tests through this summary: a file whose
  markers have no arguments has no "Presentation" section at all, and a
  file whose markers have no `cause` has no "Not dispatched" line.

## 5. Old tests covered

| Old test | Rules |
| --- | --- |
| `sparse_cpu_ids_preserve_recursion_and_signed_sample_deltas` | CPUPROFILE-5, -6, -9, -13 to -16 |
| `unclocked_samples_and_hit_counts_are_alternatives` | CPUPROFILE-17, -18, -19 |
| `invalid_profiles_fail_without_echoing_input` | CPUPROFILE-22, JSON-29 |
| `deep_reversed_cpu_graph_is_iterative_and_bounded` | CPUPROFILE-8, -23 |
| `merge_nested_durations_per_thread_without_billing_children_twice` | SPANS example 1, TRACE-13, -17, -19, -20, -23 |
| `round_absolute_endpoints_of_adjacent_chrome_events` | TRACE-15 |
| `equal_boundaries_open_in_file_order_and_crossings_use_separate_tracks` | SPANS example 2, SPANS-2, -8, -9, -10 |
| `retain_zero_time_marks_and_report_incomplete_or_unsupported_events` | TRACE-22, -25, -35, -38 |
| `profile_header_owns_clock_and_thread_across_reordered_chunks` | TRACE-30 to -37 |
| `synthetic_cpu_profile_is_not_billed_as_a_duration` | TRACE-36 |
| `reject_malformed_trace_clocks_and_unsupported_json` | TRACE-5, -16, -22, -31, JSON-11, -12, -14 |
| `every_duration_survives_partition_into_exclusive_intervals` | SPANS-11 |
| `reject_a_chunk_whose_clock_precedes_its_header` | CPUPROFILE-14 |
| `the_toolkit_writer_and_this_reader_agree_on_every_draw` | DRAW-12 |
| `the_table_needs_every_dispatch_marker_to_carry_its_draw` | DRAW-8, -9, -11 |

## Weaknesses and open questions

### Trace events

1. **Async and flow events are dropped.** `b`/`n`/`e`, the legacy
   `S`/`T`/`p`/`F`, and `s`/`t`/`f` are only counted. In real Chrome traces
   much of the interesting timing (network requests, input latency, frame
   pipeline stages, user timing measures) is async. Proposal: one track per
   async id scope, or per category, using the same span conversion.
2. **Counters (`C`) are dropped.** They could become `points` tracks with
   unit `bytes` or `count`.
3. **One odd event rejects the whole file.** A missing `ph`, a string `pid`
   or `tid` (some producers write hex strings), a `null` name, a string
   `ts`, or an `X` without `dur` ends the import. Chrome's own viewer skips
   such events. Proposal: skip and count, with a note, and reject only when
   nothing is left.
4. **`B`/`E` pairing ignores names.** An `E` closes the innermost open `B`
   whatever its name. A mismatched producer gives wrong spans without a
   warning. An unclosed `B` is dropped. Chrome and Perfetto extend it to the
   end of the trace. The note merges both unpaired kinds in one count.
5. **`B`/`E` endpoints are rounded one by one, `X` ends are rounded after
   the sum.** A `B`/`E` pair and an `X` child with fractional microseconds
   can disagree by 1 ns and create a false crossing.
6. **Crossing spans.** A span on an overlap track loses its real ancestors
   (SPANS-10), while the main track keeps billing the ancestor for the same
   time. Summing a thread's tracks counts that time twice. Chrome's importer
   truncates instead. The choice of track in SPANS-9 (nest under an
   enclosing span on any track before using an idle track) is pinned by a
   test but its motive is not documented. It keeps children with a crossing
   parent.
7. **Symbols are name plus category only.** `args` is never read, so all
   `FunctionCall`, `EvaluateScript` or `RunTask` events merge whatever
   function or URL they refer to. There is no per-event detail.
8. **Thread CPU time (`tts`, `tdur`) is ignored.** The model has a thread
   CPU column that could take it.
9. **Ordering and naming of tracks.** Tracks are ordered by numeric pid and
   tid. `thread_sort_index`, `process_sort_index`, `process_labels` and the
   convention that the main thread comes first are ignored. The label always
   embeds both ids in one string, so the pieces cannot be told apart later.
10. **Instant scope is ignored.** Global and process-scoped instants appear
    on whatever thread wrote them.
11. **Limits.** The 4,000,000 event limit counts unsupported events, so a
    trace that is mostly async events is rejected although little of it would
    be kept. The thread limit (16,384) is larger than the track limit
    (8,192), so the second one is what users hit, with a message about track
    names.
12. **Lost notes.** When a trace has only unsupported events the user sees
    "no supported samples, intervals or markers" and never learns that every
    event was of an unsupported phase.
13. **Durations that round to zero become marks without a note**, and marks
    from zero-length `B`/`E` pairs sort after other marks at the same tick.
    Both look accidental.
14. **Stack data is ignored**: per-event `sf` and `stack`, and the top-level
    `stackFrames` and `samples`.
15. **Bad naming metadata rejects the file** (`args.name` a number), while
    every other problem with metadata is ignored.

### CPU profiles

16. **Idle, program and GC samples are counted as work.** `(idle)` inflates
    totals and percentages. Decide whether to drop `(idle)`, keep it as a
    gap on the clock (MODEL-7), or keep it and mark it.
17. **`positionTicks` is ignored**, so line-level attribution is lost. The
    detail shows the function's start line, not the sampled line.
18. **Hard rejections on real-world noise.** A sample 1 microsecond after
    `endTime`, a negative first delta, or a node whose parent was lost in a
    truncated trace rejects the whole file, including all its thread tracks.
    Inside a trace a broken CPU profile should probably become a note.
19. **Inconsistent strictness inside a trace.** A profile without a header
    is a note and its chunks are never validated. A profile with a header
    and one bad chunk rejects the trace.
20. **Clock of embedded profiles.** The chunked form uses the header's `ts`
    and ignores `args.data.startTime`. The single-event form prefers
    `cpuProfile.startTime` over the event's `ts`. If a producer writes that
    start on another clock the samples are misplaced against the thread
    tracks. The old code does not check.
21. **The profile key ignores `tid` and compares raw id text.** Two headers
    with the same pid and id reject the file. `1` and `"1"` are different
    profiles.
22. **A CPU profile track is separate from its thread's interval track.**
    Nothing connects samples to the spans they fall in.
23. **Fixed labels.** A standalone profile is always `Chrome CPU` /
    `JavaScript`, also for Node, Deno or Hermes profiles.
24. **`url: null` is a positional error** while a missing `url` is fine.
    `timeDeltas` and `hitCount` written as `10.0` are errors. These follow
    field declarations, not decisions.
25. **Depth message depends on node order** (CPUPROFILE-8). Pick one.

### Draw trace

26. **Detection is by name suffix.** Any trace with an instant event whose
    name ends in " dispatch" is treated as carrying draw markers. Nothing in
    the file declares the format or its version. "Newer writer" is inferred
    from the presence of `cause`. The charter replaces this with an explicit
    frame recording format; this reader then only needs to stay for old
    files.
27. **All or nothing.** One marker without arguments drops the whole table.
    That is deliberate (DRAW-9) but harsh for a file that was cut short.
28. **Render end depends on file order and the literal name `render`.** A
    writer that emits the render span before its marker, or as `B`/`E`,
    gets no render end. A render span whose end does not fit 63 bits leaves
    the row open for a later, unrelated render span.
29. **Rows are not validated.** Nothing checks that dispatch times ascend,
    that presented is not before dispatch, or that serials ascend.
30. **A marker on another thread** counts as bare and drops the table, even
    if it is from an unrelated subsystem that happens to use the suffix.
31. **Draw times are shifted by the profile origin**, which is the earliest
    event of any thread. The writer's own zero (first dispatch) is not kept
    anywhere.

## Changes in the rewrite

Sections 1 to 3 record the old behavior. The new decoders keep it except
where a rule below says otherwise. These rules win. They answer weaknesses
3, 11 (first half), 12, 15, 16, 18, 19, 24 and 25, and part of 9 and 23.

Section 4 is not implemented by this decoder. A dispatch marker is an
ordinary instant event (TRACE-25), the profile has no draw table, and note 1
of TRACE-38 never appears. No DRAW-n rule holds.

### Trace events

- **TRACE-41** Replaces the event rows of TRACE-40 (weakness 3). An event
  that cannot be used is left out and counted. It does not reject the file.
  There are three causes, each with its own count and note (TRACE-48):

  | Cause | Events |
  | --- | --- |
  | shape | an element that is not an object. An event without `ph`, or with a `ph` that is not a string of one character. An event with a member of the wrong type that the rule for its phase reads (TRACE-42) |
  | missing | an event without a `ts`, `dur`, `id` or `args` that the rule for its phase needs |
  | time | an event whose `ts` or `dur` is not a number, is negative (also `-0`), or does not fit the clock, alone or as `ts + dur` |

  A JSON syntax error still rejects the file with its position. So do the
  limits (TRACE-51) and everything the model refuses.
- **TRACE-42** Replaces the type checks of TRACE-7 and TRACE-8. The type of
  a member is judged only by a rule that reads it. `null` is an absent
  member, in every member. An event of a phase that no rule reads may hold
  anything. Who reads what:

  | Member | Read by |
  | --- | --- |
  | `ph` | every event |
  | `name` | `X`, `B` and instant events, as the symbol. For other phases a `name` that is not a string is the same as no name |
  | `cat` | `X`, `B` and instant events |
  | `pid` | every rule but that of other metadata |
  | `tid` | every rule but those of `process_name`, `ProfileChunk` and other metadata |
  | `ts` | `X`, `B`, `E`, instant, `Profile`, `ProfileChunk`, `CpuProfile` |
  | `dur` | `X` |
  | `id` | `Profile`, `ProfileChunk` |
  | `args` | `thread_name`, `process_name`, `ProfileChunk`, `CpuProfile` |

  `pid` and `tid` are whole numbers of 64 bits with a sign, written without
  fraction or exponent. `1.0` and a string are the wrong type.
- **TRACE-43** Adds to TRACE-26. The symbol of a span or mark is structured:
  its name is the event `name`, demangled, and its module is `cat`. Two
  events with one name and different categories stay different symbols. A
  blank name is still `(unnamed)`.
- **TRACE-44** Replaces the metadata row of TRACE-40 (weakness 15). A
  `thread_name` or `process_name` event whose `args` is not an object, or
  whose `args.name` is not a string, is one more event of the shape cause in
  TRACE-41. No positional error names `Chrome thread metadata` any more. The
  length of a name and the count of names stay limits.
- **TRACE-45** Adds to TRACE-20 and TRACE-28. Every track of a thread, and
  the track of a CPU profile, carries the process id and thread id as
  numbers when they are not negative, and the process name when one is
  known. The name of the track keeps the label of TRACE-20, so old and new
  names agree. The format name of the profile is `chrome-trace`. A CPU
  profile whose id is a string shows the text of that string in its track
  name, without quotes and escapes. Profiles are still told apart, and
  ordered, by the raw text.
- **TRACE-46** Replaces the CPU profile rows of TRACE-40 (weaknesses 18 and
  19). A CPU profile inside a trace that cannot be read is left out. The
  threads and the other profiles stay. This covers every rule of section 3
  that rejects a standalone file, a bad `args` (TRACE-33), a profile over a
  budget of CPUPROFILE-20, and two `Profile` events with one pid and id.
  One note counts these profiles and gives the reason of the first one
  (TRACE-48). The reason is the message the standalone decoder would give,
  so it holds no text of the input. What the model refuses (a path that is
  too long, too many symbols) still rejects the file.
  A `Profile`, `ProfileChunk` or `CpuProfile` event that lacks its `id`,
  `ts` or `args`, or whose id is not a string or an unsigned integer of 64
  bits, or is longer than 256 bytes, is an event of TRACE-41.
  A profile without a header is still not read at all (TRACE-35).
- **TRACE-47** Replaces the last rows of TRACE-40 (weakness 12). When no
  track is left and there is at least one note, the message is
  `nothing in the trace can be used. ` followed by the notes, joined by
  `. `. When there is no note either (an empty array, or metadata only) the
  message is the model's.
- **TRACE-48** Replaces the table of TRACE-38. Notes come in this order.
  `N` is a count, `L` and `C` are the line and column of the first such
  event in the file (JSON-34).

  | Order | Text |
  | --- | --- |
  | 1 | `The event array has no closing bracket: the trace may be cut short` |
  | 2 | `Skipped events that are not objects or have a member of the wrong type (N), the first at line L, column C` |
  | 3 | `Skipped events without a ts, dur, id or args that they need (N), the first at line L, column C` |
  | 4 | `Skipped events with a ts or dur that is negative, not a number or too large (N), the first at line L, column C` |
  | 5 | `Skipped events with unsupported phases (N)` |
  | 6 | `Skipped unpaired B/E events (N)` |
  | 7 | `Additional tracks for crossing durations (N). ` and the sentence of SPANS-14 |
  | 8 | `Skipped incomplete or empty CPU profiles (N)` |
  | 9 | `Skipped CPU profiles that cannot be read (N), the first because: ` and the reason |
  | 10 | the note of CPUPROFILE-25 |
  | 11 | the note of CPUPROFILE-24 |

  The example of TRACE-38 still gives its three notes, with these texts.
- **TRACE-49** New texts for the fixed messages of sections 1.8 to 1.11.
  None holds text of the input.

  | Cause | Message |
  | --- | --- |
  | syntax | `invalid Chrome trace events at line L, column C` |
  | neither an array nor an object with `traceEvents` | `expected an array of trace events, or an object with traceEvents` |
  | two headers (as the reason in a note) | `two Profile events have the same pid and id` |
  | nothing usable | TRACE-47 |
  | limits | TRACE-51 |

- **TRACE-50** How JSON-40 applies. Only a file in array form may stop
  early: after `[`, after an event, or after the comma that follows one,
  with any white space. The events before the cut are decoded and note 1 of
  TRACE-48 is added. A file that stops inside an event is a syntax error.
  So is anything but an event after a comma. `traceEvents` in an object
  must be closed, and so must the object.
- **TRACE-51** Replaces the first row of TRACE-39 (weakness 11). The limit
  of 4,000,000 counts the events that are kept: `X`, `B`, `E`, instant and
  `ProfileChunk` events that could be used. Events of other phases, metadata
  and events left out by TRACE-41 take no room, since nothing of them is
  stored. The messages state the numbers:

  | Limit | Message |
  | --- | --- |
  | kept events | `more than 4000000 trace events to keep` |
  | named threads and processes | `more than 16384 named threads and processes` |
  | threads, CPU profile ids and `CpuProfile` events | `more than 16384 threads and CPU profiles` |
  | bytes in a name | `a thread or process name is longer than 4096 bytes` |

  An id of more than 256 bytes is no longer a limit of the file: the event
  is left out (TRACE-46). The limits of the model come from the caller and
  use the model's messages.
- **TRACE-52** A caller may force this decoder (JSON-39). It then gets the
  whole document. An array is the events. An object is read to its end in
  one pass: `traceEvents` is decoded where it stands, the last one counts
  when it comes more than once (JSON-37), `null` is absent, and an object
  without it gives the second message of TRACE-49. Anything else is a
  positional error at the first character.

### Durations

- **SPANS-14** The note for overlap tracks says what they cost (weakness 6
  stays open, see below). Its text is
  `Additional tracks for crossing durations (N). A crossing duration is billed on its own track while the thread's other tracks bill the same time to the durations open there, so the tracks of one thread can add up to more than its time`.
  Placement is unchanged: SPANS-8 to SPANS-10 hold as written.

### CPU profiles

- **CPUPROFILE-24** Decides weakness 16. `(idle)` frames are kept as
  ordinary frames, so the clock of the track has no holes and the totals
  match what other tools show for the same file. When a profile has samples
  in a node whose `functionName` is exactly `(idle)`, one note says how
  many: `I of S CPU samples are in (idle), where the thread ran nothing.
  They count like any other sample`. `I` and `S` are sums over all CPU
  profiles of the file. `(program)` and `(garbage collector)` are work of
  the thread and get no note. Dropping idle samples was not chosen because
  it changes totals without a trace of it in the profile, and a gap on the
  clock is not something a points track can show.
- **CPUPROFILE-25** Replaces the range check of CPUPROFILE-14 and the row
  "sample after `endTime`" of CPUPROFILE-22 (weakness 18). A sample before
  `startTime` or after `endTime` is kept at its own time and counted. The
  note is `CPU samples before startTime or after endTime (N). They are kept
  at their own times`. Inside a trace the start is the `ts` of the header,
  so a chunk whose deltas run before its header is kept the same way. A
  sample is only refused when its time is below 0 or does not fit 64 bits
  of nanoseconds: `a CPU sample falls outside the clock range that can be
  held`. `endTime` before `startTime` is still refused.
- **CPUPROFILE-26** Replaces the display rules of CPUPROFILE-6 with a
  structured symbol.

  | Part | Source |
  | --- | --- |
  | name | `functionName`, demangled. `(anonymous)` when blank |
  | file | `url`. When `url` is absent or empty: `script ` and `scriptId`, when that is a string or number other than `0` and the empty string |
  | line | `lineNumber + 1`. Unknown when `lineNumber` is absent or negative |
  | module | none |

  Two nodes are the same function when all parts agree, so two anonymous
  functions at different lines of one file stay apart. `columnNumber` is
  not read. `lineNumber` is an integer of 32 bits with a sign. `scriptId`
  of any other type is ignored.
- **CPUPROFILE-27** Replaces the depth rule of CPUPROFILE-8 and the last
  row of CPUPROFILE-20 (weakness 25). The depth of a call path is a limit
  of the model, with the model's message, whatever the order of the nodes.
  It is checked for the paths that carry a sample or a hit count: a branch
  that is too deep and never sampled does not reject the file. CPUPROFILE-23
  holds with the default limits.
- **CPUPROFILE-28** Decides weakness 24. `null` is an absent member for
  `nodes`, `samples`, `timeDeltas`, `startTime`, `endTime`, `children`,
  `parent`, `hitCount`, `url`, `lineNumber`, `scriptId` and `cpuProfile`.
  It is an error for `id`, `callFrame`, `functionName` and the `data` of a
  chunk. `hitCount` and every delta are whole numbers in any spelling
  (JSON-23): `10.0` and `1e1` are 10. The check of CPUPROFILE-11 runs while
  the deltas are read, so a `timeDeltas` array is refused at the first
  delta that has no sample.
- **CPUPROFILE-29** Adds to CPUPROFILE-1. The format name is `cpuprofile`
  and the track is still `JavaScript` (weakness 23 stays open for the track
  name). A forced decoder (JSON-39) reads the top-level object itself:
  unknown members are skipped, the last of a repeated member counts
  (JSON-37) at the top, in a node and in a `callFrame`, so an earlier one
  may hold anything. An object without `nodes` and `samples` is the empty
  profile of CPUPROFILE-3. A top-level array is a positional error
  (JSON-38).
- **CPUPROFILE-30** New texts for the fixed messages of CPUPROFILE-22.
  None holds text of the input.

  | Cause | Message |
  | --- | --- |
  | no samples and no hit count | `the CPU profile has no samples and no positive hit counts` |
  | a sample, `parent` or `children` names no node | `a CPU profile sample or link names a node that is not in the profile` |
  | duplicate id | `duplicate CPU node id` |
  | two different parents | `a CPU profile node has two parents` |
  | more than one root | `disconnected CPU profile nodes: more than one has no parent` |
  | a ring of nodes | `cycle in the CPU profile tree: a node is its own ancestor` |
  | deltas and samples differ in count, or only some chunks have deltas | `CPU timeDeltas do not match samples: there must be one per sample` |
  | `startTime` or `endTime` | `a CPU profile startTime or endTime is negative, not a number or too large` |
  | end before start | `CPU profile endTime precedes startTime` |
  | sample time | CPUPROFILE-25 |
  | budgets | `more than 2000000 CPU profile nodes`, `more than 2000000 CPU node links`, `more than 4000000 CPU profile samples` |

### Old tests

The old tests of section 5, but the two draw tests, have these
counterparts in `tests/chrome.rs` and `tests/cpuprofile.rs`.

| Old test | New test |
| --- | --- |
| `sparse_cpu_ids_preserve_recursion_and_signed_sample_deltas` | `cpuprofile_5_6_9_13_to_16_sparse_ids_preserve_recursion_and_signed_sample_deltas` |
| `unclocked_samples_and_hit_counts_are_alternatives` | `cpuprofile_17_18_19_unclocked_samples_and_hit_counts_are_alternatives` |
| `invalid_profiles_fail_without_echoing_input` | `cpuprofile_3_22_json_29_invalid_profiles_fail_without_echoing_input` |
| `deep_reversed_cpu_graph_is_iterative_and_bounded` | `cpuprofile_8_23_27_a_deep_reversed_graph_is_iterative_and_bounded` |
| `merge_nested_durations_per_thread_without_billing_children_twice` | `spans_1_to_7_merge_nested_durations_per_thread_without_billing_children_twice` |
| `round_absolute_endpoints_of_adjacent_chrome_events` | `trace_13_14_15_json_22_round_absolute_endpoints_of_adjacent_events` |
| `equal_boundaries_open_in_file_order_and_crossings_use_separate_tracks` | `spans_2_8_9_10_14_equal_boundaries_open_in_file_order_and_crossings_use_separate_tracks` |
| `retain_zero_time_marks_and_report_incomplete_or_unsupported_events` | `trace_22_25_35_38_retain_zero_time_marks_and_report_what_was_skipped` |
| `profile_header_owns_clock_and_thread_across_reordered_chunks` | `trace_30_to_37_the_profile_header_owns_clock_and_thread_across_reordered_chunks` |
| `synthetic_cpu_profile_is_not_billed_as_a_duration` | `trace_36_a_synthetic_cpu_profile_is_not_billed_as_a_duration` |
| `reject_malformed_trace_clocks_and_unsupported_json` | `trace_16_17_22_40_an_event_that_cannot_be_used_alone_rejects_the_file`, `trace_2_4_52_json_6_14_15_37_a_forced_decoder_finds_the_events_itself`, `trace_5_47_a_trace_with_nothing_to_show_says_what_it_held` |
| `every_duration_survives_partition_into_exclusive_intervals` | `spans_11_every_duration_survives_partition_into_exclusive_intervals` |
| `reject_a_chunk_whose_clock_precedes_its_header` | `cpuprofile_14_25_a_chunk_whose_clock_precedes_its_header` |

Two changed their outcome. The events of the malformed trace test now
reject a file only when nothing else is in it (TRACE-41). The chunk whose
clock precedes its header is kept, with the note of CPUPROFILE-25.

### Still open

Weaknesses 1, 2, 4, 5, 6, 7, 8, 10, 13, 14, 17, 20, 21 and 22 are as they
were. So are the ordering half of 9 and the limit half of 11 (more threads
are allowed than the model has tracks). Section 4 and its weaknesses 26 to
31 wait for the frame recording format of the charter.

New ones:

- A file in array form that was cut inside an event is refused. Dropping
  the unfinished event would be kinder (TRACE-50).
- Two different functions on one line of one file, as in minified code,
  are one symbol, because `columnNumber` is not read (CPUPROFILE-26).
- `pid` and `tid` written as hex strings are the wrong type (TRACE-42).

For weakness 6 the proposed design is to split instead of adding tracks. A
span that crosses the end of the span open above it is cut at that end. The
part inside nests as an ordinary child. The rest opens again at the same
tick under the next span that is still open, or as a root, and is cut again
if it crosses that one too. Every piece keeps the symbol of its span. A
thread then has one track, no time is billed twice, and the total of each
span is kept. The cost is that one span shows as several records, which a
note would state. SPANS-11 would hold per piece.
