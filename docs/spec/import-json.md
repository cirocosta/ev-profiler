# JSON import: choosing a decoder

This spec covers the step between "the file is JSON" and "a format decoder
runs". It also holds the rules that every JSON decoder shares: how strict the
JSON reader is, how numbers become integers, how errors are worded, and what
the decoders assume about the profile model.

The format decoders have their own specs:

- `import-chrome.md`: Trace Event JSON and V8 `.cpuprofile`.
- `import-firefox.md`: Firefox processed profiles and Samply.
- `import-speedscope.md`: speedscope files.

Rule ids are stable. Tests cite them.

## 1. Input contract

The file layer (another spec) hands over a byte buffer. These rules state what
the JSON layer assumes and what it does itself.

- **JSON-1** The bytes are already decompressed, have no UTF-8 byte order
  mark, are at most 256 MiB (268,435,456 bytes), and their first byte that is
  not whitespace is `{` or `[`. The JSON layer does not check the size again.
- **JSON-2** Leading ASCII whitespace (space, tab, LF, FF, CR) is skipped
  before the first byte is examined.
- **JSON-3** The file name and extension play no part in choosing a JSON
  decoder. Only the outer shape of the document does.

## 2. Selection

- **JSON-4** If the first byte is `[`, the whole document is a Trace Event
  array. The Chrome trace decoder receives the whole document. No other
  format is considered.
- **JSON-5** If the first byte is `{`, the top-level object is scanned once.
  Only the presence of these seven member names matters: `traceEvents`,
  `nodes`, `head`, `profiles`, `shared`, `meta`, `threads`. Names are matched
  exactly and case-sensitively. Every other member is skipped.
- **JSON-6** A recognized member whose value is the JSON literal `null`
  counts as absent.
- **JSON-7** The type of a recognized member is not examined at this step.
  `{"nodes": 7}` selects the CPU profile decoder, which then rejects it.
- **JSON-8** The position of a member inside the object does not matter.
  This holds for every object in every JSON format in these specs.
- **JSON-9** The decoder is chosen by the first row that matches, in this
  order:

  | Order | Condition on the top-level object | Decoder | What the decoder receives |
  | --- | --- | --- | --- |
  | 1 | `traceEvents` present | Chrome trace | the value of `traceEvents` only |
  | 2 | `nodes` present | V8 CPU profile | the whole document |
  | 3 | `meta` and `threads` both present | Firefox processed profile | the values of `meta`, `threads`, and `shared` if present |
  | 4 | `profiles` or `shared` present | speedscope | the values of `shared` and `profiles` |
  | 5 | `head` present | none, rejected | see JSON-11 |
  | 6 | none of the above | none, rejected | see JSON-12 |

- **JSON-10** In row 4 both members are required. If `shared` is absent the
  file is rejected with "speedscope needs shared.frames". If `profiles` is
  absent it is rejected with "speedscope needs profiles". `shared` is checked
  first.
- **JSON-11** An object with `head` and none of the members of rows 1 to 4
  is the old Chrome CPU profile layout (a nested `head` tree). It is
  rejected. The message must say it is a legacy CPU profile and tell the
  user to export a `.cpuprofile` that has `nodes` and `samples`. Old text:
  "legacy CPU profile, export a .cpuprofile with nodes and samples".
- **JSON-12** Any other object is rejected. The message must list the
  accepted JSON shapes. Old text: "expected Chrome traceEvents, an event
  array, a .cpuprofile with nodes, speedscope or processed Firefox JSON".

Examples. Each line is a whole file.

| Input | Result |
| --- | --- |
| `[]` | Chrome trace decoder. It then fails: no supported content. |
| `{"displayTimeUnit":"ns","traceEvents":[...]}` | Chrome trace. `displayTimeUnit` is skipped. |
| `{"traceEvents":[...],"nodes":[...]}` | Chrome trace. Row 1 wins. |
| `{"traceEvents":null,"nodes":[...]}` | V8 CPU profile (JSON-6). |
| `{"nodes":[...],"meta":{},"threads":[]}` | V8 CPU profile. Row 2 wins. |
| `{"head":{},"nodes":[...]}` | V8 CPU profile. `head` only matters in row 5. |
| `{"meta":{...},"threads":[...],"shared":{...},"profiles":[...]}` | Firefox. Row 3 wins over row 4. |
| `{"meta":{...},"shared":{...}}` | Rejected: "speedscope needs profiles". Surprising: a Firefox file without `threads` is reported as speedscope. |
| `{"threads":[],"profiles":[]}` | Rejected: "speedscope needs shared.frames". |
| `{"shared":{"frames":[]}}` | Rejected: "speedscope needs profiles". |
| `{"meta":{}}` | Rejected with the JSON-12 message. `meta` alone selects nothing. |
| `{"head":{}}` | Rejected with the JSON-11 message. |
| `{}` | Rejected with the JSON-12 message. |

## 3. Strictness of the JSON reader

- **JSON-13** The reader accepts strict RFC 8259 JSON only. Comments,
  trailing commas, single quotes, `NaN` and `Infinity` are syntax errors.
- **JSON-14** After the top-level value only whitespace may follow. Anything
  else rejects the file. Example: `[{"ph":"I","ts":0}] {}` is rejected.
- **JSON-15** For the object form the whole document is checked as JSON
  before any decoder runs. A syntax error anywhere, including inside a member
  that no decoder reads, rejects the file. Example: the one-byte file `{` is
  rejected.
- **JSON-16** For the array form there is no separate check. Events are
  decoded one at a time. A syntax error at any point rejects the file. No
  partial profile is ever returned.
- **JSON-17** No decoder builds a generic value tree of the document.
  Recognized members are kept as byte ranges of the input and decoded later.
  Arrays of events, nodes, samples, strings and table columns are consumed
  one element at a time, and each decoder checks its budget before it stores
  the next element. Memory in use is bounded by the limits in each spec, not
  by what the file declares.
- **JSON-18** Inside any object that a decoder reads, members it does not
  know are skipped, whatever their type or size.
- **JSON-19** Inside any object that a decoder reads, a known member that
  appears twice rejects the file with a positional error (JSON-27). A
  repeated unknown member is skipped. This applies to the seven names of
  JSON-5 as well. See the weaknesses section: this looks accidental.
- **JSON-20** String values are unescaped before use. Non-ASCII text is kept
  as is. Example: a speedscope frame named `λ` yields a symbol named `λ`.

## 4. Numbers

Time and weight are integers in the model. The decoders never form a binary
floating point value from the input. They convert the decimal text.

- **JSON-21** A number is read from its JSON text: digits, an optional
  fraction, an optional exponent (`e` or `E`, optional sign). The conversion
  is exact decimal arithmetic.
- **JSON-22** Scaled conversion. A field with a unit conversion multiplies
  the value by a power of ten and rounds to an integer. Rounding is half up
  on the magnitude: if the first dropped decimal digit is 5 or more, the
  result is one larger. Each format spec gives the power of ten per field.
- **JSON-23** Whole-number conversion. A field that must be whole accepts any
  spelling whose value is an integer: `1024`, `1024.0`, `2e3`, `1.5e1`. It
  rejects any value with a nonzero digit below the units place: `1.25`,
  `1.00001`, `1e-200`.
- **JSON-24** The conversion works on magnitudes. Whether a leading `-` is
  allowed is stated per field. Where it is not allowed, `-0` is rejected too.
- **JSON-25** Overflow is a rejection. Values never wrap or saturate.
  `1e200` is rejected wherever a time or weight is expected.
- **JSON-26** A string, boolean, `null`, array or object where a time or
  weight number is expected is rejected. Numeric strings such as `"12"` are
  not accepted as numbers.

Examples of scaled conversion, microseconds to nanoseconds (multiply by
1000):

| Text | Result (ns) | Why |
| --- | --- | --- |
| `1.2346` | 1235 | 1234.6 rounds up |
| `0.0004` | 0 | 0.4 rounds down |
| `0.0005` | 1 | 0.5 rounds up |
| `1700000000123456.001` | 1700000000123456001 | exact, would not survive a double |
| `1.700000000123456004e15` | 1700000000123456004 | exponent form, exact |
| `18446744073709551616` | rejected | exceeds the unsigned 64-bit range after scaling |
| `-1` | rejected | where no sign is allowed |

Some fields are not times or weights (ids, indices, counts, flags, hit
counts, time deltas of CPU profiles). They are plain JSON integers and each
format spec gives their range. A fraction or exponent in such a field is a
positional error (JSON-27), even if the value is whole: `"id": 1.0` is
rejected.

## 5. Errors

- **JSON-27** Positional errors. A JSON syntax error, a missing required
  member, a member of the wrong JSON type, an integer outside its range, or a
  duplicated known member produces a message of the form
  `invalid <what> at line <L>, column <C>`. `<what>` names the part being
  decoded. The names are listed below.
- **JSON-28** Semantic errors use a fixed message per cause. The format
  specs list them.
- **JSON-29** No error message contains text taken from the input: no
  symbol names, no string values, no thread names, no unit strings. The old
  tests plant the word `secret` in names, weights, ids and units and check
  that no message contains it.
- **JSON-30** The first error ends the import. There are no partial results.
- **JSON-31** The old wording of each message is given in the specs as the
  reference. The wording may change. What the message must tell the user is
  stated next to it. The old tests pin only a few substrings, listed in each
  spec.

`<what>` values in the old code:

| Decoder | `<what>` | Part |
| --- | --- | --- |
| selection | `profile JSON` | the top-level object |
| Chrome | `Chrome trace events` | the event array and each event |
| Chrome | `Chrome thread metadata` | `args` of a naming metadata event |
| Chrome | `CPU profile` | the top level of a `.cpuprofile` |
| Chrome | `CPU nodes`, `CPU children`, `CPU samples`, `CPU timeDeltas` | arrays of a CPU profile |
| Chrome | `CPU profile chunk` | `args` of an embedded CPU profile event |
| Firefox | `Firefox metadata`, `Firefox shared tables`, `Firefox threads`, `Firefox thread`, `Firefox thread tables`, `Firefox strings`, `Firefox column`, `Firefox thread ID` | as named |
| speedscope | `speedscope shared.frames`, `speedscope frames`, `speedscope profiles`, `speedscope samples`, `speedscope frame indices`, `speedscope weights`, `speedscope events` | as named |

## 6. What the JSON decoders rely on from the model

The model has its own spec. These are the properties the decoders depend on.
They are restated so the decoder rules can be read alone. If the model spec
disagrees, the model spec wins and this section must be fixed.

- **MODEL-1** A profile has a source label, an ordered list of tracks, an
  ordered list of notes, an optional list of draws, and a clock origin.
- **MODEL-2** A track has a name, a kind and a unit. Kind is one of
  `intervals` (each record is the exclusive time of the innermost open span),
  `points` (each record is a weight observed at an instant) and `aggregate`
  (no clock). Unit is one of `time` (nanoseconds), `samples`, `bytes`,
  `count`. An `intervals` track must have unit `time`.
- **MODEL-3** A symbol is a pair (name, detail). The name must contain a
  non-whitespace character. Symbols are interned: the same pair is the same
  symbol. Name plus detail may be at most 65,536 bytes.
- **MODEL-4** A call path is a list of symbols, outermost caller first. Paths
  are interned by (parent path, symbol). Recursion is kept: `a > b > b` has
  three nodes and is different from `a > b`. Equal symbol sequences give the
  same path, across tracks.
- **MODEL-5** A record is (time, weight, call path). The path must be
  non-empty and the weight positive. On an `aggregate` track the time of a
  record is the sum of the weights added before it, in the order added. The
  track total is the sum of its weights.
- **MODEL-6** A mark is (time, symbol) on a clocked track. `aggregate`
  tracks cannot hold marks.
- **MODEL-7** A decoder can extend the clock range with a tick that carries
  no record ("the recording covered this instant").
- **MODEL-8** When the profile is finished, on every clocked track records
  are sorted by time and marks are sorted by time. Both sorts are stable:
  equal times keep the order in which the decoder added them.
- **MODEL-9** The clock origin is the earliest tick among all records, marks
  and extension ticks of clocked tracks. It is subtracted from every clocked
  time, so the earliest becomes 0. The origin is kept on the profile, in
  nanoseconds, as a signed value wide enough for any decoder (the old code
  uses 128 bits). A decoder may adjust the stored origin afterwards.
- **MODEL-10** Draw times (MODEL-14) are moved by the same origin.
- **MODEL-11** On an `intervals` track, records must not overlap after
  sorting. If they do the import fails: "overlapping exclusive intervals on
  one track".
- **MODEL-12** A track with no records and no marks is removed when the
  profile is finished. If no track remains the import fails: "no supported
  samples, intervals or markers in this profile".
- **MODEL-13** A `points` or `intervals` track may carry one thread CPU
  column: one optional nanosecond delta per kept record, plus a raw total, an
  attributed total and a count of missing values. The deltas follow their
  records through the sort of MODEL-8. The number of deltas must equal the
  number of records.
- **MODEL-14** A draw is one row of a presentation table: dispatch time,
  target time, refresh interval, optional serial, optional presented time,
  optional render end, `skipped`, `dropped`, and an optional "asked for the
  next frame" flag. Times are signed nanoseconds on the profile clock.
- **MODEL-15** Notes are short messages for the user. At most 32 are kept
  and each is at most 4,096 bytes. More or longer notes are dropped silently.
- **MODEL-16** Symbol names that are mangled Rust names are demangled by the
  model after import. A decoder passes names through unchanged.
- **MODEL-17** Limits enforced by the model, shared by all decoders:

  | Limit | Value | Old message |
  | --- | --- | --- |
  | call path depth | 1,024 | "profile exceeds the call path or depth limit" |
  | distinct call path nodes | 2,000,000 | same message |
  | distinct symbols | 500,000 | "too many profile symbols" |
  | bytes in one symbol (name + detail) | 65,536 | "empty or oversized profile symbol" |
  | total symbol and track name text | 64 MiB | "profile labels exceed 64 MiB" |
  | tracks (counted before empty ones are removed) | 8,192 | "too many tracks or invalid track name" |
  | bytes in a track name, and it must not be blank | 65,536 | same message |
  | records + marks + draw rows | 4,000,000 | "profile exceeds 4000000 records" |
  | track total | must fit unsigned 64 bits | "track total overflow" |

## 7. Old tests covered here

| Old test | Rules |
| --- | --- |
| `reject_malformed_trace_clocks_and_unsupported_json` (the `{}`, `{"head":{}}` and trailing `{}` cases) | JSON-11, JSON-12, JSON-14 |
| file-layer test that `{` alone is rejected | JSON-15 |
| `invalid_profiles_fail_without_echoing_input` and the other "without echoing" tests | JSON-29 |
| `retain_zero_time_marks_and_report_incomplete_or_unsupported_events` (timestamp digits) | JSON-21, JSON-22 |
| `round_absolute_endpoints_of_adjacent_chrome_events` | JSON-22 |
| `reject_unrepresentable_or_unpaired_sample_weights_without_echoing_input` | JSON-23, JSON-25, JSON-26 |

## Weaknesses and open questions

1. **Selection looks at member names only.** Any object with a member named
   `nodes` goes to the CPU profile decoder, and any object with `shared` or
   `profiles` goes to speedscope. Real files that hit this:
   - A V8 `.heapsnapshot` has top-level `nodes` (a flat integer array). It
     is sent to the CPU profile decoder and fails with a positional error
     about "CPU nodes" that does not help.
   - A V8 `.heapprofile` (sampling heap profile) has top-level `head` and
     `samples`. It gets the "legacy CPU profile" message, which is wrong.
   - A Firefox profile whose `threads` is missing or `null` is reported as
     "speedscope needs profiles".
   Proposal: check one cheap discriminator per format before committing
   (speedscope `$schema`, Firefox `meta.preprocessedProfileVersion` or
   `meta.version`, CPU profile `nodes[0].callFrame`), and word the final
   error from what was actually seen.

2. **The legacy `head` CPU profile is rejected**, although it is a plain
   tree with `hitCount` per node and could be read as an aggregate track.
   Decide whether to keep rejecting.

3. **The unprocessed Gecko profile** (the browser's raw format, also written
   by tools such as `perf script report gecko` and simpleperf) has `meta` and
   `threads` and is routed to the Firefox decoder, which rejects it with
   advice to save from Firefox Profiler. That is correct but it is a common
   input. See `import-firefox.md`.

4. **A Trace Event array without the closing `]` is rejected.** The Trace
   Event format allows a producer to omit the final bracket so that a
   crashed process still leaves a usable file. Chrome's own tools accept it.
   The old code does not. Proposal: accept a missing final `]`, with or
   without a trailing comma, and add a note.

5. **Object-form traces lose their other members without a note.**
   `metadata`, `stackFrames`, `samples`, `systemTraceEvents`,
   `displayTimeUnit` and others are skipped silently. `stackFrames` plus
   `samples` is real sampling data in the Trace Event format.

6. **Positions in errors are local, not file positions.** For the object
   form, a positional error inside `traceEvents`, `meta`, `shared`, `threads`,
   `profiles`, or any nested array reports a line and column counted from the
   start of that value, not from the start of the file. For a Firefox column
   the position is almost always "line 1" of that column. The skipped leading
   whitespace of JSON-2 also shifts the position. Proposal: report absolute
   byte offset or absolute line and column, and add the member path
   (`threads[3].samples.weight`).

7. **Two passes for the object form.** JSON-15 means the document is scanned
   once to find the members and again by the decoder. It also means a syntax
   error late in the file hides a perfectly readable trace. Keep or change,
   but decide on purpose.

8. **Duplicate members (JSON-19).** The rejection of a repeated known
   member, and the silent acceptance of a repeated unknown member, come from
   the JSON library, not from a decision. RFC 8259 leaves duplicates
   undefined. Decide one policy.

9. **Objects written as arrays.** The old JSON library also accepts a JSON
   array where a decoder expects an object with known members, assigning the
   elements to the members in declaration order. A trace event written as
   `["X", 1, 2, "name", ...]` is therefore accepted. This is an accident. The
   rules in these specs say "object" and mean it. The rewrite should reject
   arrays there. It is listed here because it is a behavior difference.

10. **Nesting depth.** The old code has no explicit limit on JSON nesting
    depth. It relies on the JSON library to skip unknown values without
    recursion. The charter asks for an explicit depth limit per decoder. The
    rewrite must state one and test a deeply nested unknown member
    (`{"x":[[[[...]]]],"traceEvents":[...]}`) for both stack use and time.

11. **Invalid UTF-8.** It is not clear from the old code whether invalid
    UTF-8 inside a skipped string is rejected or passed over. Inside a string
    that is used it is rejected. The rewrite should pick one rule and test it.

12. **`null` as absent (JSON-6)** is applied to the seven selection names
    and to optional members generally, but not to members with a default
    value. For example a Chrome event with `"pid": null` is a positional
    error while `"ts": null` means "no ts". Each format spec lists which
    members tolerate `null`. The split follows how the old code declared its
    fields and is not principled.

13. **Other JSON profile formats are not recognized at all**: pprof JSON
    renderings, Perfetto's JSON export when it uses members other than
    `traceEvents`, and the frame recording format of this project (which the
    file layer detects before JSON selection in the old code). The charter
    adds pprof, which is protobuf, so this may not matter.

## Changes in the rewrite

The rules above record the old behavior. The new JSON layer keeps them
except where a rule below says otherwise. These rules win. They answer
weaknesses 1, 4, 6, 8, 9, 10 and 11.

- **JSON-32** The input is checked as UTF-8 before any JSON rule runs
  (DETECT-27). Invalid UTF-8 anywhere, also inside a member that is
  skipped, is refused as "not text".
- **JSON-33** Arrays and objects nest at most 128 deep, counted from the
  top of the document. One more level is a positional error at the
  bracket that opens it. Skipping a value walks it in a loop, so nesting
  uses no stack, and a document of millions of open brackets is refused
  at bracket 129.
- **JSON-34** Replaces the local positions of JSON-27. Line and column
  are counted in the payload the JSON layer received, for every value,
  however deep it sits and however late it is decoded. A column is a
  character, not a byte. Both start at 1.
- **JSON-35** An escaped surrogate pair is one character. An escaped
  half pair has no character: it becomes U+FFFD and the string is kept.
  A profile is not refused over one odd name.
- **JSON-36** Selection looks at two more names. `$schema` selects
  speedscope, as `profiles` does. `snapshot` marks a V8 heap snapshot:
  with it, `nodes` does not select the CPU profile decoder, and the
  message says a heap snapshot holds no samples of time. `shared`
  selects speedscope only without `meta`, so a Firefox profile that
  lost its `threads` is not called speedscope. The message of JSON-11
  says the file is a legacy CPU profile or a sampling heap profile,
  since both have `head`.
- **JSON-37** Replaces JSON-19. When a member appears more than once in
  an object, the last one is used, known or not. This is what
  `JSON.parse` does.
- **JSON-38** Where a rule says object, an array is refused, and the
  other way around (weakness 9).
- **JSON-39** Errors of selection carry the format name `json`. Errors
  of a decoder carry the decoder's name: `chrome-trace`, `cpuprofile`,
  `firefox` or `speedscope`. A caller uses the same names to force a
  decoder (DETECT-33); a forced decoder finds its members itself and
  does not run selection.
- **JSON-40** A Trace Event array may stop without its closing `]`,
  with or without a trailing comma, as the format allows for a producer
  that crashed. The decoder adds a note. An object-form file must be
  complete.

Still open: reading the legacy `head` layout, the unprocessed Gecko
profile, and the `stackFrames` plus `samples` members of an object-form
trace.
