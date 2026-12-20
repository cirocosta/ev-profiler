# Firefox import: processed profiles and Samply

This spec covers the Firefox Profiler "processed profile" JSON format. It is
what Firefox Profiler saves, and what Samply writes. Rules are `FIREFOX-n`.

Read `import-json.md` first. It defines how the decoder is selected, how
numbers are converted (JSON-21 to JSON-26), the error forms (JSON-27 to
JSON-31) and the model assumptions (MODEL-n).

Two non-ASCII characters are part of the format and of the output. They are
written literally in this spec:

- `µs`: U+00B5 MICRO SIGN followed by `s`, a unit string in the file.
- ` · `: space, U+00B7 MIDDLE DOT, space, a separator in symbol details.

## 1. Recognition

- **FIREFOX-1** A top-level object with both `meta` and `threads` is decoded
  as a Firefox processed profile (JSON-9 row 3). The top-level `shared`
  member is used when present. No other top-level member is read. In
  particular `libs`, `pages`, `counters`, `profilerOverhead` and `processes`
  are ignored.
- **FIREFOX-2** The profile source label is `Firefox / Samply`.

## 2. Metadata

- **FIREFOX-3** `meta` must be an object. These members are read:

  | Member | Required | Type | Use |
  | --- | --- | --- | --- |
  | `preprocessedProfileVersion` | yes | integer 0 to 4,294,967,295 | marks the file as processed, FIREFOX-4 |
  | `symbolicated` | no | boolean or `null` | FIREFOX-57 |
  | `sampleUnits` | no | object or `null` | holds the two members below |
  | `sampleUnits.time` | no | string or `null` | FIREFOX-6 |
  | `sampleUnits.threadCPUDelta` | no | string or `null` | FIREFOX-44 |

  A member of the wrong type is a positional error for `Firefox metadata`.
  Everything else in `meta` is ignored, including `startTime`, `interval`,
  `product`, `categories`, `markerSchema` and `version`.
- **FIREFOX-4** `preprocessedProfileVersion` must be present and not `null`.
  Otherwise the file is rejected. The message must say a processed profile
  is expected and tell the user to save the profile from Firefox Profiler
  first. Old text: "expected a processed Firefox profile. Save the profile
  from Firefox Profiler first". This is what an unprocessed Gecko profile
  gets.
- **FIREFOX-5** The value of the version is not used. Every version number
  is accepted. The layout is detected from which members exist (section 3).
- **FIREFOX-6** If `sampleUnits.time` is present it must be exactly `ms`.
  Anything else rejects the file: "Firefox timeline must use milliseconds".
  When it is absent, milliseconds are assumed.

## 3. Layouts and versions

The format moved its tables several times. The old code does not branch on
the version number. It looks at which members exist. The version column
below is what the old code's comments claim; see the open questions.

| What | Older layout | Newer layout | Claimed since |
| --- | --- | --- | --- |
| strings | `stringArray` in each thread | `shared.stringArray` | v56 |
| source file names | `funcTable.fileName`, a string index | `funcTable.source`, an index into `sources`, whose `filename` column holds string indices. `sources` sits next to the `stringArray` in use | v58 |
| call path tables (`stackTable`, `frameTable`, `funcTable`, `resourceTable`) | in each thread | in `shared` | v60 |
| parent of a stack row | `stackTable.prefix`: absolute row index, `null` for a root | `stackTable.prefixOffset`: distance back to the parent row, 0 for a root | v66 |
| "this function has no resource, file, line, column" | `null` or -1 in the column | bits in `funcTable.flags` | v75 |

- **FIREFOX-7** Strings. If `shared.stringArray` is present, it is the
  string table for every thread, and `shared.sources` is the source table.
  Otherwise each thread uses its own `stringArray` and its own `sources`. A
  thread without a `stringArray` then has an empty string table.
- **FIREFOX-8** Call path tables. If `shared.stackTable` is present, the
  four tables of `shared` are used for every thread, and tables inside
  threads are ignored. They are resolved once. Otherwise each thread's own
  tables are used and resolved per thread. A thread without a `stackTable`
  then has no call paths, and any sample of that thread with a non-null
  stack is an error (FIREFOX-36).
- **FIREFOX-9** The two choices are independent. All of these combinations
  work: everything per thread (old test, version 49); shared strings and
  sources with per-thread call path tables (old test, version 58); everything
  shared (old test, version 75).
- **FIREFOX-10** Where a `stackTable` is used, a `frameTable` and a
  `funcTable` must sit next to it: "missing Firefox frame table", "missing
  Firefox function table". `resourceTable` is optional.

## 4. Tables

- **FIREFOX-11** Every table is an object with a `length` (non-negative
  integer, required) and one array per column. Every column that is read
  must have exactly `length` elements: "Firefox table column has the wrong
  length". The declared `length` is checked against its limit before any
  column is read. No memory is reserved from the declaration alone.
- **FIREFOX-12** `stringArray` is an array of strings. A non-string element
  is a positional error for `Firefox strings`. Large entries are allowed
  (profiles store screenshots there). A string is only checked when it is
  used as a label: an index outside the array, or a string longer than 65,536
  bytes, rejects the file with "invalid Firefox string index or oversized
  label".
- **FIREFOX-13** `resourceTable`: the column `name` holds string indices
  (unsigned 32-bit). Other columns (`lib`, `host`, `type`) are ignored. An
  absent table is an empty table.
- **FIREFOX-14** `sources`: the column `filename` holds string indices. The
  column may also be called `name`. An absent table is an empty table.
- **FIREFOX-15** `funcTable` columns:

  | Column | Required | Element type | Use |
  | --- | --- | --- | --- |
  | `name` | yes | string index | symbol name |
  | `flags` | no | integer 0 to 255 | presence bits, FIREFOX-17 |
  | `resource` | no | signed 32-bit integer or `null` | index into `resourceTable` |
  | `source` | no | signed 32-bit integer or `null` | index into `sources` |
  | `fileName` | no | signed 32-bit integer or `null` | string index |
  | `lineNumber` | no | signed 32-bit integer or `null` | line |
  | `columnNumber` | no | signed 32-bit integer or `null` | column |

  `isJS`, `relevantForJS` and other columns are ignored.
- **FIREFOX-16** Without a `flags` column, a value of an optional column is
  present when it is not `null` and not negative. `null` and -1 both mean
  "none".
- **FIREFOX-17** With a `flags` column, a value is present only when its bit
  is set in the function's flags and the value is not `null` and not
  negative. When the bit is clear the value is not looked at, so a padding 0
  is not mistaken for index 0.

  | Bit | Value | Guards |
  | --- | --- | --- |
  | 2 | 4 | `resource` |
  | 3 | 8 | `source` and `fileName` |
  | 4 | 16 | `lineNumber` |
  | 5 | 32 | `columnNumber` |

- **FIREFOX-18** Symbol name: the string at `name`. If it is empty or only
  whitespace the name is `(unnamed)`.
- **FIREFOX-19** Symbol detail, built in this order:
  1. The resource name, if `resource` is present: the string at
     `resourceTable.name[resource]`. An index outside the table: "invalid
     Firefox resource index".
  2. The file, if present. The file is the string at
     `sources.filename[source]` when `source` is present ("invalid Firefox
     source index" if outside the table), otherwise the string at `fileName`
     when that is present. If the detail is not empty, ` · ` is put before
     the file.
  3. If there is a file and `lineNumber` is present: `:<line>`.
  4. If step 3 applied and `columnNumber` is present: `:<column>`.
  Line and column are written as they are in the file. A line or column
  without a file is dropped.

  | Resource | File | Line | Column | Detail |
  | --- | --- | --- | --- | --- |
  | `lib.so` | none | none | none | `lib.so` |
  | none | `index.js` | 8 | 3 | `index.js:8:3` |
  | `libA` | `frame.rs` | 8 | none | `libA · frame.rs:8` |
  | none | none | 8 | 3 | empty |

- **FIREFOX-20** Symbols are interned by (name, detail) (MODEL-3). Two
  functions with the same name and the same detail are one symbol. Two
  functions with the same name, file and line but different resources are
  different symbols (old test: `draw` in `libA` and in `libB`).
- **FIREFOX-21** Every row of a `funcTable` that is in use is resolved,
  whether a frame refers to it or not. A bad index in an unused function
  rejects the file.
- **FIREFOX-22** `frameTable`: only the column `func` is read. It holds
  indices into `funcTable`. Outside the table: "invalid Firefox function
  index". Not read: `address`, `inlineDepth`, `nativeSymbol`, `category`,
  `subcategory`, `line`, `column`, `innerWindowID`, `implementation`. The
  `nativeSymbols` table is not read at all.
- **FIREFOX-23** `stackTable`: the column `frame` holds indices into
  `frameTable` ("invalid Firefox frame index" outside it). Exactly one of
  `prefix` and `prefixOffset` must be present: "expected Firefox prefix or
  prefixOffset" when both or neither are. `category` and `subcategory` are
  ignored.
- **FIREFOX-24** `prefix` elements are unsigned 32-bit integers or `null`.
  `null` marks a root. A number is the index of the parent row, which must be
  an earlier row: "invalid Firefox stack prefix".
- **FIREFOX-25** `prefixOffset` elements are unsigned 32-bit integers. 0
  marks a root. Otherwise the parent is the row that many rows earlier, so
  the offset of row `i` must be at most `i`. A larger offset or a `null`:
  "invalid Firefox stack offset".
- **FIREFOX-26** The call path of stack row `i` is the path of its parent
  row followed by the symbol of the function of its frame. Paths are
  outermost first. Recursion is kept (MODEL-4). Different frames of the same
  function give the same path node. Paths deeper than 1,024 fail with the
  model's depth message; the old test checks for the word "depth".

  Example: with strings `["main","lib.so","0x2a",...]`, functions `main` and
  `0x2a`, frames `[func 0, func 1]`, and
  `"stackTable":{"length":3,"prefixOffset":[0,1,1],"frame":[0,1,1]}`, the
  three rows are `main`, `main > 0x2a`, `main > 0x2a > 0x2a`.

## 5. Threads and tracks

- **FIREFOX-27** `threads` must be an array of objects. These members are
  read:

  | Member | Required | Type | Use |
  | --- | --- | --- | --- |
  | `name` | yes | string | track name |
  | `processName` | no | string or `null` | track name |
  | `pid` | no | JSON integer (signed 64-bit) or string, or `null` | track name |
  | `tid` | no | JSON integer (signed 64-bit) or string, or `null` | track name |
  | `samples` | no | object or `null` | section 6 |
  | `markers` | no | object or `null` | section 8 |
  | tables of section 4 | per layout | objects | FIREFOX-7, FIREFOX-8 |

  Everything else is ignored: `processType`, `isMainThread`, `registerTime`,
  `unregisterTime`, `pausedRanges`, `nativeAllocations`, `jsAllocations` and
  others.
- **FIREFOX-28** Each element of `threads` becomes exactly one track, in
  file order. There is no grouping by process and no reordering. A track
  that ends with no record and no mark is removed (MODEL-12).
- **FIREFOX-29** Track name, built in this order:
  1. Start with `name`.
  2. If `processName` is present, not empty, and different from `name`:
     `<processName> / <name>`.
  3. If `pid` or `tid` is present: append ` [<pid>:<tid>]`. A missing one is
     written `?`. A string id is used verbatim, without quotes. A number is
     written in decimal.

  | Thread | Track name |
  | --- | --- |
  | `{"name":"app"}` | `app` |
  | `{"name":"app","pid":"42","tid":"42"}` | `app [42:42]` |
  | `{"name":"worker","processName":"app","pid":"42","tid":43}` | `app / worker [42:43]` |
  | `{"name":"markers","pid":"42","tid":"44.1"}` | `markers [42:44.1]` |
  | `{"name":"main","pid":13}` | `main [13:?]` |
  | `{"name":"GeckoMain","processName":"GeckoMain"}` | `GeckoMain` |

- **FIREFOX-30** A `pid` or `tid` that is neither a string nor a JSON
  integer (an object, a fraction, a boolean) is a positional error for
  `Firefox thread ID`.
- **FIREFOX-31** The kind and unit of the track come from
  `samples.weightType`:

  | `weightType` | Kind | Unit |
  | --- | --- | --- |
  | absent, `null`, or `samples` | `points` | `samples` |
  | `bytes` | `points` | `bytes` |
  | `tracing-ms` | `intervals` | `time` |
  | anything else | rejected: "unknown Firefox sample weight type" | |

  A thread without `samples` gets a `points` / `samples` track, which then
  holds only marks.

## 6. Samples

- **FIREFOX-32** `samples` is a table (FIREFOX-11) with these members:

  | Member | Required | Type | Use |
  | --- | --- | --- | --- |
  | `length` | yes | integer | row count |
  | `stack` | yes | column of stack row index (unsigned 32-bit) or `null` | call path |
  | `time` | one of the two | column of numbers, milliseconds | absolute time |
  | `timeDeltas` | one of the two | column of numbers, milliseconds | time since the previous row |
  | `weight` | no | column of numbers, or `null` for the whole member | FIREFOX-37 |
  | `weightType` | no | string or `null` | FIREFOX-31 |
  | `threadCPUDelta` | no | column of unsigned 64-bit integer or `null` | section 7 |

  `eventDelay`, `responsiveness`, `category` and other columns are ignored.
- **FIREFOX-33** Exactly one of `time` and `timeDeltas` must be present:
  "expected Firefox time or timeDeltas" when both or neither are.
- **FIREFOX-34** Time values are milliseconds on the profile's own clock.
  They may be fractional and may be negative. With `time`, each value is the
  row's time. With `timeDeltas`, the row's time is the sum of all deltas up
  to and including its own, starting from 0. Deltas may be negative.
- **FIREFOX-35** Precision and rounding. A time, a delta or a tracing weight
  is read exactly to 15 decimal places of a millisecond (one billionth of a
  nanosecond), rounding half up on the magnitude beyond that. Sums are made
  at that precision. Only the final time of a row is rounded to whole
  nanoseconds, half away from zero. Rounding error does not accumulate.

  | Input | Row times (ns) |
  | --- | --- |
  | `"timeDeltas":[0,4e-7,4e-7,4e-7]` | 0, 0, 1, 1 (sums 0, 0.4, 0.8, 1.2 ns) |
  | `"timeDeltas":[1,0.000001,1.25,1]` | 1000000, 1000001, 2250001, 3250001 |
  | `"time":[4.123456]` | 4123456 |
  | `"time":[-1]` | -1000000 |

  A time that is not a JSON number, or whose rounded value is outside the
  signed 64-bit nanosecond range, rejects the file: "invalid or overflowing
  Firefox timestamp". Example: a delta of `1e25`.
- **FIREFOX-36** `stack` gives the row's call path by index into the stack
  rows in use (FIREFOX-8). An index outside them: "invalid Firefox sample
  stack". `null` means the row has no stack.
- **FIREFOX-37** Weights. Without a `weight` column (absent or `null`) every
  row has weight 1. With it, every element is checked, also on rows that are
  dropped for another reason:
  - A value that starts with `-`, including `-0`: "negative Firefox
    comparison weights are unsupported".
  - For `samples` and `bytes`: the value must be a whole number (JSON-23)
    that fits unsigned 64 bits: "expected whole Firefox sample or byte
    weight". `1.25`, `null` and strings are rejected.
  - For `tracing-ms`: the value is a duration in milliseconds read as in
    FIREFOX-35.
- **FIREFOX-38** `points` tracks (`samples`, `bytes`). A row with a stack
  and a weight above 0 becomes one record: (row time, weight, path). Any
  other row gives no record, and its time extends the clock range (MODEL-7).
- **FIREFOX-39** `intervals` tracks (`tracing-ms`). The start is the rounded
  row time. The end is the exact sum of row time and weight, then rounded
  (FIREFOX-35). A row with a stack and end > start becomes one record:
  (start, end - start, path). Any other row gives no record. Its start
  extends the clock range, and when end > start so does the last tick before
  its end.

  Example: `"time":[4.123456],"weight":[0.125],"weightType":"tracing-ms"`
  gives a record at 4,123,456 ns with weight 125,000 ns.
- **FIREFOX-40** Rows without a stack are counted over the whole file and
  reported in a note (FIREFOX-57). Rows dropped only because their weight is
  0 are not counted anywhere.
- **FIREFOX-41** On a `tracing-ms` track, a row that has a stack and a
  weight that is not zero, but whose start and end round to the same
  nanosecond, is counted and reported in a note (FIREFOX-57).
- **FIREFOX-42** Records need not be in time order in the file. The model
  sorts them and keeps file order for equal times (MODEL-8). Overlapping
  records on a `tracing-ms` track reject the file (MODEL-11).
- **FIREFOX-43** Dropped rows still define the clock. Example, pinned by a
  test: `"time":[0,100,120,130],"stack":[null,0,0,0],"weight":[1,1,1,0]`
  gives two records, at 100 ms and 120 ms. The origin is 0, not 100 ms,
  because of the stackless row at 0. The recording ends at 130,000,001 ns
  (one tick after the zero-weight row at 130 ms). A selection of 0 to 10 ms
  contains no record. A selection of 100 to 121 ms contains both.

  With `"weightType":"tracing-ms"`, `"weight":[20,10,1,4]` and
  `"stack":[null,0,0,null]`: records 100 to 110 ms and 120 to 121 ms, total
  11,000,000 ns, origin 0, recording end 134,000,000 ns.

## 7. Thread CPU deltas

`threadCPUDelta[i]` is the CPU time the thread used between sample `i-1` and
sample `i`. It is independent of the sample weight.

- **FIREFOX-44** The unit is `meta.sampleUnits.threadCPUDelta`:

  | Unit string | Scale to nanoseconds |
  | --- | --- |
  | `ns` | 1 |
  | `µs` | 1000 |
  | anything else, absent, or `null` | unknown |

- **FIREFOX-45** Unknown unit: the column is not read and not validated. No
  CPU column is attached. If any thread has a `threadCPUDelta` member and a
  `samples.length` above 0, one note is added (FIREFOX-57). Time is never
  invented. Old test: units `variable CPU cycles` and `null` both give no CPU
  column, unchanged sample totals, and a note containing "CPU deltas".
- **FIREFOX-46** Known unit: the column must have `length` elements, each an
  unsigned 64-bit JSON integer or `null`. Negative numbers, fractions and
  strings are positional errors for `Firefox column`. A value times the
  scale, or the running raw total, beyond unsigned 64 bits rejects the file:
  "Firefox thread CPU time overflow".
- **FIREFOX-47** The CPU column attached to the track (MODEL-13) is:
  - raw total: the sum of every non-null value, scaled. It includes row 0
    and rows that produced no record.
  - missing: the number of `null` values in the whole column.
  - deltas: one entry per row that produced a record, in row order. The
    entry is the scaled value, or "none" when the value is `null`. For row 0
    the entry is always "none": the first delta has no earlier sample to
    measure from.
  - attributed total: the sum of the deltas that are not "none".
- **FIREFOX-48** The deltas move with their records when the model sorts by
  time.

  Example, pinned by a test, unit `ns`:

  ```json
  {"length":8,"stack":[0,2,1,null,0,1,2,0],"weight":[1,2,3,4,0,6,7,8],
   "time":[3,1,1,2,3,4,2,1],"threadCPUDelta":[50,11,0,13,9,null,16,17]}
  ```

  Rows 3 (no stack) and 4 (weight 0) give no record. After sorting, the
  record weights are 2, 3, 8, 7, 1, 6 (rows 1, 2, 7, 6, 0, 5) and the deltas
  are 11, 0, 17, 16, none, none. Missing 1. Raw total 116. Attributed total
  44. With unit `µs` every number is 1000 times larger.
- **FIREFOX-49** When `samples.length` is 0 no CPU column is attached, even
  if `threadCPUDelta` is present. With a known unit the member must then be
  an empty array (FIREFOX-46). A thread that only has markers must not look
  measured.
- **FIREFOX-50** A CPU column is attached whenever the unit is known, the
  member is present and `length` is above 0, including when no row produced
  a record.

## 8. Markers

- **FIREFOX-51** `markers` is a table (FIREFOX-11) with these members:

  | Member | Required | Element type | Use |
  | --- | --- | --- | --- |
  | `length` | yes | integer | row count |
  | `name` | yes | string index | mark name |
  | `startTime` | see below | number, milliseconds, or anything on rows that do not use it | start |
  | `time` | see below | same | used as the start column when `startTime` is absent |
  | `endTime` | when a row needs it | same | end |
  | `phase` | no | integer 0 to 255 | FIREFOX-52 |

  One of `startTime` and `time` must be present, even when `length` is 0:
  "missing Firefox marker times". `data` and `category` are ignored.
- **FIREFOX-52** Each row becomes marks according to its phase. Without a
  `phase` column every row has phase 0.

  | Phase | Meaning in the format | Marks |
  | --- | --- | --- |
  | 0 | instant | `<name>` at start |
  | 1 | interval | `<name> (start)` at start and `<name> (end)` at end |
  | 2 | interval start | `<name> (start)` at start |
  | 3 | interval end | `<name> (end)` at end |
  | 4 and above | none | rejected: "invalid Firefox marker phase" |

- **FIREFOX-53** Only the endpoints a phase uses are read. The other cell
  of the row may hold `null`, 0 or anything else. A used endpoint is
  converted like a sample time (FIREFOX-35), and a `null` there is rejected
  with the timestamp message. A phase 1 or 3 row without an `endTime` column:
  "missing Firefox marker end". A phase 1 row whose end is before its start:
  "reversed Firefox marker interval".
- **FIREFOX-54** A mark's symbol has the name of FIREFOX-52 and an empty
  detail. `<name>` is the string at the row's `name` index, or `(unnamed)`
  when that string is blank. Markers never become records. An interval
  marker is two marks. Marks are sorted by time by the model. For equal
  times, row order is kept, and the start mark of a row precedes its end
  mark.

  Example, pinned by a test, strings 3 = `pulse`, 4 = `paint`:

  ```json
  {"length":4,"phase":[0,1,2,3],"name":[3,4,4,4],
   "startTime":[-1,1,5,0],"endTime":[null,4,0,6]}
  ```

  With the origin at -1 ms the marks are: `pulse` at 0, `paint (start)` at
  2,000,000, `paint (end)` at 5,000,000, `paint (start)` at 6,000,000,
  `paint (end)` at 7,000,000 ns. The `null`, the 0 in `endTime` of row 2 and
  the 0 in `startTime` of row 3 are never read.

## 9. Clock

- **FIREFOX-55** All threads share one clock: milliseconds from the
  profile's own zero. Times can be negative. `meta.startTime` (wall clock)
  is not read and plays no part.
- **FIREFOX-56** The profile's clock origin (MODEL-9) is the earliest tick
  of any record, mark or dropped sample row in any thread, as signed
  nanoseconds on the file's clock. It can be negative.

  | File | Origin (ns) |
  | --- | --- |
  | section 12 example (a marker at -1 ms is the earliest tick) | -1000000 |
  | one tracing sample at 4.123456 ms | 4123456 |
  | samples at 0, 100, 120, 130 ms, the first without a stack | 0 |

## 10. Notes

- **FIREFOX-57** Notes are added in this order when they apply:

  | Order | Text | When |
  | --- | --- | --- |
  | 1 | `Skipped samples without a stack (N)` | N > 0 rows with a `null` stack, all threads |
  | 2 | `Some frames may be unsymbolicated. Only embedded names are available.` | `meta.symbolicated` is `false`, or any resolved function name is `0x` followed by one or more hexadecimal digits and nothing else |
  | 3 | `Tracing intervals rounded to zero nanoseconds (N)` | N > 0 rows of FIREFOX-41 |
  | 4 | `Skipped thread CPU deltas without nanosecond or microsecond units.` | FIREFOX-45 |

  The old tests check for the substrings "without a stack", "symbolicated"
  and "CPU deltas".

## 11. Limits and rejections

- **FIREFOX-58**

  | Limit | Value | Old message |
  | --- | --- | --- |
  | sum of `samples.length` and `markers.length` over all threads, checked on the declared lengths | 4,000,000 | "too many Firefox samples or markers" |
  | entries in one `stringArray` | 2,000,000 | "too many Firefox strings" |
  | `length` of one `stackTable` or one `frameTable` | 2,000,000 | "too many Firefox stacks or frames" |
  | `length` of one `funcTable` | 500,000 | "too many Firefox functions" |
  | `length` of one `resourceTable` or `sources` | 500,000 | "too many Firefox resources or sources" |
  | bytes in one string used as a label | 65,536 | "invalid Firefox string index or oversized label" |
  | label text expanded over the whole file | 268,435,456 bytes (256 MiB) | "Firefox label expansion exceeds the input limit" |

  The last limit counts name + detail of every function row resolved, and
  name + suffix of every mark, each time, including repeats of the same
  string. It bounds the work a small file can cause by referring to one long
  string many times. With per-thread tables every thread's functions count.
  The model limits of MODEL-17 also apply.
- **FIREFOX-59** Positional errors use these names: `Firefox metadata`,
  `Firefox shared tables`, `Firefox threads`, `Firefox thread` (a thread's
  own members, including `samples` and `markers` headers), `Firefox thread
  tables`, `Firefox strings`, `Firefox column` (any table column),
  `Firefox thread ID`.
- **FIREFOX-60** Each change below, applied to the example of section 12,
  must be rejected, and no message may contain the word `secret`.

  | Changed member | New value | Reason |
  | --- | --- | --- |
  | `shared.stackTable.prefixOffset` | `[0,2,1]` | offset reaches before row 0 |
  | `shared.stackTable.frame` | `[1,1,2]` | frame index outside the table |
  | `shared.frameTable.func` | `[0,2]` | function index outside the table |
  | `shared.funcTable.name` | `[0,50]` | string index outside the table |
  | `shared.funcTable.resource` | `[0,3]` | resource index outside the table |
  | `threads[0].samples.length` | `4000001` | row limit, before any column is read |
  | `threads[0].tid` | `{"value":"secret"}` | id is not a string or integer |
  | `threads[0].samples.stack` | `[0,1,2,4]` | stack index outside the table |
  | `threads[0].samples.timeDeltas` | `[0,1,2]` | wrong column length |
  | `threads[0].samples.timeDeltas` | `[0,1,2,1e25]` | time overflow |
  | `threads[0].samples.weight` | `[1,-1,1,1]` | negative weight |
  | `threads[0].samples.weight` | `[1,1.25,1,1]` | weight is not whole |
  | `threads[0].samples.weight[0]` | `"secret"` | not a number, on a row without a stack |
  | `threads[0].samples.weightType` | `"secret"` | unknown weight type |
  | `threads[0].samples.threadCPUDelta` | `[1,2,3]` or `[1,2,3,4,5]` | wrong column length |
  | `threads[0].samples.threadCPUDelta` | `[1,2,-1,0]` | negative |
  | `threads[0].samples.threadCPUDelta` | `[1,"secret",3,4]` | not a number |
  | `threads[0].samples.threadCPUDelta` | `[18446744073709551615,0,0,0]` | overflow when scaled |
  | `threads[0].samples.threadCPUDelta` | `[18446744073709551,1,0,0]` | raw total overflows |
  | `threads[2].markers.name` | `[3,4,4,4,4]` | wrong column length |
  | `threads[2].markers.endTime` | `[0,0,0,4]` | row 1 ends before it starts |
  | `threads[2].markers.phase` | `[0,0,2,7]` | invalid phase |
  | `meta.sampleUnits.time` | `"bytes"` | FIREFOX-6 |
  | `meta.preprocessedProfileVersion` | `null` | FIREFOX-4 |
  | `shared.stackTable` | 1,025 rows, each the child of the one before | depth, message contains "depth" |

## 12. Full example

This is the Samply-shaped file the old tests use. The old test also wraps it
in gzip and reads it through the file layer.

```json
{"meta":{"preprocessedProfileVersion":75,"symbolicated":false,
         "sampleUnits":{"time":"ms","threadCPUDelta":"µs"}},
 "shared":{
   "stringArray":["main","lib.so","0x2a","pulse","paint"],
   "resourceTable":{"length":1,"name":[1]},
   "funcTable":{"length":2,"name":[0,2],"resource":[0,0],"source":[0,0],"flags":[0,4]},
   "frameTable":{"length":2,"func":[0,1]},
   "stackTable":{"length":3,"prefixOffset":[0,1,1],"frame":[0,1,1]}},
 "threads":[
   {"name":"app","pid":"42","tid":"42",
    "samples":{"length":4,"stack":[null,2,1,0],"weightType":"samples","weight":[1,7,2,0],
               "timeDeltas":[1,0.000001,1.25,1],"threadCPUDelta":[1,0,0,0]}},
   {"name":"worker","processName":"app","pid":"42","tid":43,
    "samples":{"length":1,"stack":[2],"time":[0.5],"weight":null}},
   {"name":"markers","pid":"42","tid":"44.1",
    "markers":{"length":4,"phase":[0,1,2,3],"name":[3,4,4,4],
               "startTime":[-1,1,5,0],"endTime":[null,4,0,6]}}]}
```

Result:

- Source `Firefox / Samply`. Origin -1,000,000 ns. Three tracks.
- Symbols: `main` with empty detail (flags 0: the `resource` 0 is padding),
  and `0x2a` with detail `lib.so` (flags 4: resource only; the `source` 0 is
  padding and there is no `sources` table).
- Track 0 `app [42:42]`: `points` / `samples`, total 9, two records.

  | Time (ns) | Weight | Path | CPU delta |
  | --- | --- | --- | --- |
  | 2000001 | 7 | `main > 0x2a > 0x2a` | 0 |
  | 3250001 | 2 | `main > 0x2a` | 0 |

  Row 0 has no stack. Row 3 has weight 0. CPU column: raw total 1,000 ns
  (the 1 microsecond of row 0), attributed total 0, missing 0.
- Track 1 `app / worker [42:43]`: one record at 1,500,000 ns, weight 1, the
  same path as the first record of track 0. No CPU column.
- Track 2 `markers [42:44.1]`: no records, five marks as in FIREFOX-54. No
  CPU column.
- Notes: `Skipped samples without a stack (1)` and the unsymbolicated note
  (both because `symbolicated` is false and because of the name `0x2a`).

Second example, per-thread tables, used by the old test with versions 49 and
58. The version 49 file:

```json
{"meta":{"preprocessedProfileVersion":49,"symbolicated":true},
 "threads":[{"name":"main","pid":13,"tid":2,
   "stringArray":["root","draw","index.js"],
   "stackTable":{"length":2,"frame":[0,1],"prefix":[null,0]},
   "frameTable":{"length":2,"func":[0,1]},
   "funcTable":{"length":2,"name":[0,1],"resource":[-1,-1],"fileName":[null,2],
                "lineNumber":[null,8],"columnNumber":[null,3]},
   "samples":{"length":1,"stack":[1],"time":[4.123456],"weight":[0.125],
              "weightType":"tracing-ms"}}]}
```

The version 58 file differs in three places: the strings are in
`"shared":{"stringArray":[...],"sources":{"length":1,"filename":[2]}}`, the
thread has no `stringArray`, and the `funcTable` has `"source":[null,0]`
instead of `fileName`.

Result for both: one track `main [13:2]`, `intervals` / `time`, total
125,000 ns, origin 4,123,456 ns. Its one record has path `root > draw`,
where `root` has an empty detail and `draw` has detail `index.js:8:3`.

## 13. Old tests covered

| Old test | Rules |
| --- | --- |
| `gzipped_shared_tables_keep_weights_recursion_and_marker_boundaries` | section 12, FIREFOX-17, -26, -29, -35, -38, -47, -52, -54, -56, -57 |
| `per_thread_tables_and_shared_strings_keep_source_locations_separate` | FIREFOX-7, -8, -9, -16, -19, -39, section 12 second example |
| `missing_samples_still_define_the_shared_clock` | FIREFOX-43 |
| `sourced_functions_in_different_resources_stay_distinct` | FIREFOX-19, -20 |
| `byte_weights_keep_the_clock_and_fractional_deltas_accumulate` | FIREFOX-31, -35, -38 |
| `missing_stacks_do_not_hide_invalid_weights` | FIREFOX-37 |
| `thread_cpu_follows_sorted_rows_and_keeps_raw_totals` | FIREFOX-44, -47, -48 |
| `cpu_with_unknown_units_does_not_invent_time` | FIREFOX-45 |
| `an_empty_cpu_column_does_not_make_a_marker_thread_look_measured` | FIREFOX-49 |
| `rejects_misaligned_negative_and_overflowing_cpu_deltas` | FIREFOX-46, -60 |
| `rejects_corrupt_tables_and_non_measurements` | FIREFOX-60 |

The `byte_weights` test in full: a thread with `"weightType":"bytes"`,
`"stack":[0,null,0,2]`, `"timeDeltas":[0,4e-7,4e-7,4e-7]`,
`"weight":[512,128,64,8]` gives a `points` / `bytes` track with total 584
and three records at 0, 1 and 1 ns.

## Weaknesses and open questions

1. **Version numbers are not checked, and the version facts are
   unverified.** The table in section 3 repeats what the old code's comments
   say (v56, v58, v60, v66, v75). The old code never compares the version
   number, so nothing in it proves these numbers. Before fixtures are made,
   check them against the Firefox Profiler format changelog. Also decide
   whether a version newer than the newest one tested should be accepted
   silently, accepted with a note, or rejected. Today a future layout change
   is either accepted by luck or fails with an unrelated table error.

2. **The unprocessed Gecko format is rejected.** It is what the browser
   produces before processing and what several other tools write (for
   example `perf script report gecko` and simpleperf). The message sends the
   user to Firefox Profiler. Decide whether to read it.

3. **Frame-level data is dropped.** Only `frameTable.func` is read. Lost:
   the sampled line and column of each frame (the detail shows the
   function's declaration line), addresses, inline depth, native symbols,
   and above all categories. Firefox marks idle time, GC, layout and so on
   by category, not by function name, so idle samples are counted as work
   here.

4. **Counters, allocations and overhead are ignored**: top-level `counters`
   (memory, power, process CPU), per-thread `nativeAllocations` and
   `jsAllocations`, `profilerOverhead`. Allocation tables would map to
   `bytes` tracks. Nothing tells the user they were present.

5. **Processes and thread order.** The processed format lists the threads
   of all processes in one array, and each thread carries its `pid` and
   `processName`. The importer keeps file order and puts the process into
   the track name string. There is no grouping, no "main thread first", and
   `isMainThread`, `processType`, `meta.initialVisibleThreads` and
   `meta.initialSelectedThreads` are ignored. The ids are baked into the
   name, so later code cannot filter by process. A top-level `processes`
   member (sub-process profiles, as in the unprocessed format) is ignored
   without a note.

6. **Markers are reduced to named ticks.** The payload (`data`) is dropped,
   so marks have no detail. Interval markers become two marks with suffixes
   instead of a span. Phase 2 and 3 rows are not paired. One reversed
   interval, or one phase above 3, rejects the whole file. A marker table
   with `length` 0 and no `startTime` column is rejected ("missing Firefox
   marker times"), which looks accidental.

7. **Negative weights reject the file.** Firefox Profiler writes them in
   comparison profiles. Deciding to refuse is fine; it should be a clear
   "comparison profiles are not supported" rather than a per-row error. `-0`
   is rejected as negative.

8. **`null` inside a `weight` column** is rejected as "not whole". Check
   whether real files contain it.

9. **CPU delta units.** Only `ns` and `µs` (with U+00B5) are known. The
   Greek mu (U+03BC) spelling is not matched. `variable CPU cycles`, the
   Windows unit, is dropped with a note; it could be shown as a relative
   quantity. With an unknown unit the column is not validated at all, so the
   same broken column is an error on Linux and silent on Windows.

10. **CPU deltas of dropped rows.** A delta on a row without a stack, or
    with weight 0, is in the raw total but attributed to nothing. Often
    those are the idle rows, so this is defensible, but it means raw and
    attributed totals can differ a lot with no explanation in the output.

11. **Zero-weight rows vanish without a note**, while stackless rows are
    counted. A file where all weights are 0 fails with the generic "no
    supported samples".

12. **Eager function resolution and limits.** Every function row is turned
    into a symbol even if unused, so an unused corrupt row rejects the file
    and all rows count against the 500,000 limits. Large Firefox profiles
    can have more functions than that. With shared tables (v60 and later)
    one stack table serves all threads and the 2,000,000 row limit is then a
    limit on the whole recording. Measure real profiles before fixing these
    numbers.

13. **Label budget.** The 256 MiB expansion budget charges marker names on
    every occurrence. A marker-heavy but honest profile with long marker
    names could hit it. The budget also equals the file size limit by
    reference, not by reasoning.

14. **Thread names.** `name` is required. A thread without it is a
    positional error for the whole file. A thread whose name is empty and
    that has no process name fails with the model's "too many tracks or
    invalid track name", which does not point at the cause.

15. **The clock has no wall-clock anchor.** `meta.startTime` is ignored, so
    the stored origin is relative to an unknown zero and a Firefox recording
    cannot be lined up with another recording. The model's origin could
    carry `meta.startTime` plus the offset.

16. **`tracing-ms` assumes non-overlapping rows.** If a real file has
    overlapping tracing samples the import fails late with the model's
    overlap message. It is not known whether producers guarantee this.

17. **Structure detection can mix layouts.** A file with `shared.stackTable`
    but no `shared.stringArray` resolves shared functions against an empty
    string table and fails with a string index error. A file with
    `shared.sources` but per-thread strings ignores the shared sources.
    Keying on the version, once verified, would give better errors.

18. **Error positions** inside columns are relative to the column
    (`import-json.md`, weakness 6). "invalid Firefox column at line 1,
    column 9" does not tell the user which thread or column.

19. **More than 8,192 threads** fail on the model's track limit even when
    most would be removed as empty, because every thread gets a track before
    its content is known.

20. **Sub-nanosecond precision.** Keeping 15 decimals of a millisecond is
    more than any producer writes. It is pinned by a test (deltas of 4e-7
    ms). The rewrite can choose another internal precision as long as the
    examples of FIREFOX-35 still hold.

## Changes in the rewrite

The rules above record the old behavior. The new decoder keeps them except
where a rule below says otherwise. These rules win. They answer weaknesses
1, 11, 13 and 18, and parts of 3, 4, 5, 6, 7, 9, 12 and 17.

- **FIREFOX-61** Replaces FIREFOX-1 and FIREFOX-2. The decoder receives the
  whole document and finds `meta`, `threads`, `shared`, `libs` and
  `counters` itself, so it works when a caller forces it (JSON-39). The
  top level must be an object, and it is walked to its end before anything
  is decoded, so a file that is not JSON is refused as such. A member that
  is `null` is absent. Without `meta` or `threads`: "expected a Firefox
  profile with meta and threads". The positional name of the top level is
  `Firefox profile`. Errors carry the format name `firefox`; the label
  `Firefox / Samply` is gone.
- **FIREFOX-62** Replaces FIREFOX-5 in part. The layout is still taken
  from the members that exist. Two cases get words of their own:
  - `meta.preprocessedProfileVersion` is absent and `meta.version` is
    there. This is the unprocessed Gecko profile: "this is an unprocessed
    Gecko profile: it has meta.version and no
    meta.preprocessedProfileVersion. Load it in Firefox Profiler and save
    the profile from there". Without `meta.version` the message of
    FIREFOX-4 stays.
  - The version is above 79, the newest in the format's changelog when the
    decoder was written. The file is read, with the note "The profile's
    format version (N) is newer than the newest that this reader knows
    (79). Its layout was taken from the members it has."
- **FIREFOX-63** Replaces the detail of FIREFOX-19 and FIREFOX-20. A
  symbol has four parts: name, module, file and line. The module is the
  library or resource of the function (FIREFOX-64). The file is found as
  in FIREFOX-19 step 2, and the line is `funcTable.lineNumber`; a line
  without a file is dropped, and so is a line that is 0 or absent.
  `columnNumber` is not read. Two functions are one symbol when all four
  parts are equal. A name like `0x2a` keeps its module, so an address
  still says which library it is in.

  | Resource | File | Line | Module | File | Line |
  | --- | --- | --- | --- | --- | --- |
  | `lib.so` | none | none | `lib.so` | empty | none |
  | none | `index.js` | 8 | empty | `index.js` | 8 |
  | `libA` | `frame.rs` | 8 | `libA` | `frame.rs` | 8 |
  | none | none | 8 | empty | empty | none |

- **FIREFOX-64** Replaces "`lib` is ignored" in FIREFOX-13 and
  FIREFOX-22. The module of a function is the first of these that exists:
  1. the `name` of the library at `resourceTable.lib[resource]` (the
     layout before version 70);
  2. the `name` of the library at `frameTable.lib` of the frame through
     which a sample first reaches the function (version 70 and later);
     with a `frameTable.flags` column the value counts only when bit 1
     (value 2) is set;
  3. the resource name of FIREFOX-19 step 1, as it is written;
  4. nothing.

  A library `name` is the short name (`libxul.so`), where the resource
  name can be a full path. Libraries are the top-level `libs` array, or
  the thread's own `libs` when the top level has none (the layout before
  version 41). Each element is an object whose `name` is a string, `null`
  or absent. A `lib` value is a signed 32-bit integer or `null`; `null`,
  a negative number, an index outside the list and a library with a blank
  name all mean "no library". A `lib` column has the length of its table.
  The positional name is `Firefox libraries`, and the list holds at most
  500,000 entries.
- **FIREFOX-65** Adds to FIREFOX-18. A symbol name is demangled before it
  is interned, so the Rust and C++ names that Samply writes for a file
  without debug information read like source. A blank name is
  `(unnamed)`. The check for an address-like name (FIREFOX-57) uses the
  name as it is written.
- **FIREFOX-66** Replaces FIREFOX-21. Every index of every row of every
  table in use is checked when the table is read, used or not: frame,
  function, string, resource and source indices and the parent of each
  stack row. A symbol and a call path are made only when a sample reaches
  them. So a function that no sample uses does not count against the
  limits of the model, does not spend the label budget, and cannot raise
  the unsymbolicated note. A stack row deeper than 1,024 is refused only
  when a kept sample uses it, with the model's message, which names the
  limit and no longer holds the word "depth". Stack rows are resolved in a
  loop with a memo per row, never by recursion.
- **FIREFOX-67** Replaces the label limit of FIREFOX-12 and FIREFOX-58.
  The longest label is the model's (65,536 bytes by default, and what the
  caller's limits say), and a longer one is the model's refusal. A string
  index outside the array is "invalid Firefox string index".
- **FIREFOX-68** Adds to FIREFOX-29. The track name is unchanged. The
  track also carries the process id and thread id as numbers, when the
  file's value is a non-negative integer or a string of decimal digits,
  and the process name as `processName` has it. An id like `44.1` stays
  in the name only.
- **FIREFOX-69** `meta.initialSelectedThreads` is an array of
  non-negative integers, `null` or absent. Its first element is an index
  into `threads`. That thread's track is the profile's preferred track,
  when it is kept.
- **FIREFOX-70** Idle time is reported, not removed. `meta.categories` is
  an array of objects, `null` or absent; the first with the `name` `Idle`
  is the idle category. `frameTable.category` is then read: a signed
  32-bit integer or `null` per frame. With a `frameTable.flags` column
  (version 71 and later) a category counts only when bit 2 (value 4) is
  set. The category of a stack row is that of its frame, or else that of
  its parent row, or else not idle. When at least one kept sample is
  idle, a note says "Samples in the Idle category count like any other (N
  of M samples with a category, P.p%)." N and M count kept rows, not
  weights, over the tables that have a category column. Without an `Idle`
  category nothing is read and nothing is said.
- **FIREFOX-71** Replaces the second sentence of FIREFOX-40. Rows with a
  stack and weight 0 are counted over the whole file: "Skipped samples
  with zero weight (N)". The example of section 12 now has this note with
  N = 1.
- **FIREFOX-72** Adds to FIREFOX-44. `μs` with U+03BC GREEK SMALL LETTER
  MU is the same unit as `µs` with U+00B5.
- **FIREFOX-73** Replaces the mark part of FIREFOX-58. The label of a
  mark is made once for each pair of name and suffix, and spends the label
  budget once. A function spends its name, module and file once, when it
  is first used. A profile with many markers of one long name is no longer
  refused.
- **FIREFOX-74** Replaces the last sentence of FIREFOX-51. A marker table
  with `length` 0 needs no column. A column that is there must be an empty
  array.
- **FIREFOX-75** `shared.stackTable` without `shared.stringArray` is
  refused: "Firefox shared call path tables need shared.stringArray for
  their names". No real layout has one without the other.
- **FIREFOX-76** A file with a non-empty top-level `counters` array, or a
  thread whose `jsAllocations` or `nativeAllocations` is not `null`, gets
  the note "Counters and allocation tables are not read." The members are
  checked as JSON and not decoded.
- **FIREFOX-77** Replaces FIREFOX-56 for files with a time below zero.
  The model counts ticks from 0 up and cannot store an origin below zero.
  Such a file is read twice: once to find its earliest time, and once
  more with that time as tick 0. All ticks are distances from it, so the
  records and marks are those of FIREFOX-54 and FIREFOX-56. The stored
  origin is 0, and a note says "The file's clock starts below zero. Tick 0
  of the profile is N ns on that clock." For the example of section 12, N
  is -1000000. A file without a time below zero is read once and its
  origin is as in FIREFOX-56. The reversed interval of FIREFOX-53 is
  judged on the rounded nanoseconds.
- **FIREFOX-78** Messages. No message repeats text of the file (JSON-29).
  - A limit of FIREFOX-58 states its value: "more than 4000000 Firefox
    samples or markers", "more than 2000000 Firefox strings", "more than
    2000000 Firefox stacks or frames", "more than 500000 Firefox
    functions", "more than 500000 Firefox resources or sources", "more
    than 500000 Firefox libraries", "Firefox labels expand to more than
    256 MiB of text".
  - A column of the wrong length: "a Firefox table column does not have
    the length of its table".
  - A negative weight: "a Firefox sample weight is negative. Comparison
    profiles are not supported".
  - Positions are those of JSON-34: line and column in the whole file.
  - The columns of samples and of markers are read side by side, a row at
    a time. When two columns are wrong, the error is that of the earlier
    row. A column that is too short or too long is found at the row where
    it ends, so an error in an earlier row comes first.
  - A weight that is not whole is found in bounded time, whatever its
    exponent says.
- **FIREFOX-79** The version column of section 3 was checked against the
  changelog of the format, and all five rows are right: `shared.stringArray`
  since 56, `sources` since 58, shared call path tables since 60,
  `prefixOffset` since 66, `funcTable.flags` since 75. The changelog has
  more that matters here. The decoder follows each by the members that
  exist, like the rest:

  | Since | Change | Rule |
  | --- | --- | --- |
  | 41 | `libs` moved from each thread to the top level | FIREFOX-64 |
  | 50 | `timeDeltas` may replace `time` | FIREFOX-33 |
  | 53 | `stackTable` lost `category`; a stack has the category of its frame or of its parent | FIREFOX-70 |
  | 70 | `lib` moved from `resourceTable` to `frameTable`, -1 for none | FIREFOX-64 |
  | 71 | `frameTable.flags`: bit 1 guards `lib` and `address`, bit 2 guards `category`; no `null` in the columns | FIREFOX-64, FIREFOX-70 |
  | 76 to 79 | marker schemas and one column of `sources`; nothing that is read | |

Still open: the unprocessed Gecko profile (weakness 2, now with a message
of its own); the line, column, address and inline depth of a frame, and
categories other than idle (3); counters, allocation tables and overhead,
which are noted and not read (4); grouping by process, thread order and
`isMainThread` (5); marker payloads, spans for interval markers and the
pairing of phases 2 and 3 (6); `null` inside a `weight` column (8);
`variable CPU cycles` and the unvalidated column of an unknown unit (9);
CPU deltas of dropped rows (10); the numbers of the limits, which no real
profile has been measured against (12); thread names (14); the wall-clock
anchor (15); overlapping `tracing-ms` rows (16); `shared.sources` beside
per-thread strings (17); a track for every thread before its content is
known (19). A file whose rows all have weight 0 still fails with the
model's refusal of an empty profile, so its note of FIREFOX-71 is not
seen. Idle samples are counted and noted; the model has no way yet to
hold them apart. An origin below zero needs a signed origin in the model;
until then FIREFOX-77 stands in.
