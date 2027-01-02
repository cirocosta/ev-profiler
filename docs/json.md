# JSON contract (schema 2)

Use `--json` for programmatic queries, including `formats`. Successful commands write one JSON object followed by a newline to stdout. `folded`, `report`, `record` and help are not JSON queries. Read/select/compare errors leave stdout empty and return a nonzero exit status with a diagnostic on stderr; see [exit codes](cli.md#exit-status-and-errors).

## Compatibility and integer precision

Check `schema` before consuming an answer. Under schema 2 existing fields and meanings are preserved; additive fields may appear, so ignore unknown fields. Schema 2 separates a logical function from physical sampled source sites. Function counts, function rows, tree paths and caller chains aggregate logical identity; physical stacks preserve observed locations; a stack frame with a known file and positive line has optional `source_line_origin` (`observed` for a recorded frame site, `symbol` for symbol metadata fallback, which does not establish the sampled instruction location), and grouped file/line function counts refer to distinct logical functions. Physical frame objects may also contain `recorded_inline: true` when the recorder explicitly marks an inline expansion; absence means unknown, not an ordinary machine call. The two physical contexts can have separate stack rows. Schema 1 consumers must not assume identical identity semantics. For `top --by line`, `groups.source_line_evidence` partitions the entire selection’s own weight into `observed`, `symbol`, and `unknown` in base units, independent of row limit. For `top --by inline`, `groups.inline_evidence` has `leaf_recorded_inline`, `leaf_unknown` (an own-weight partition), `stack_with_recorded_inline`, and `stack_with_unknown` (inclusive weights, which can overlap). They cover the whole selection in base units regardless of row limit. An empty selection has zero evidence weights. Group names are `recorded_inline` and `unknown`; the latter means no positive marker, not verified non-inlined execution.

Times and weights are exact integers, never floating-point percentages. Time is in nanoseconds (`*_ns`, and weights in tracks of unit `time`); bytes or counts use their respective units. Weights can require the full unsigned 64-bit range. `origin_ns` is a signed 128-bit decimal integer represented as a string. Pprof capture time is also a signed decimal string (64-bit Unix nanoseconds). Use an integer-capable parser rather than a double when exactness matters. Values of `null` indicate unknown or not requested, except that unknown function module/file strings are empty, and unknown line is zero. Names and messages contain the raw input strings, including control characters: escape or sanitize them before display.

## Read an example

This is the actual top-cost answer for a shipped Go mutex recording, with just one of the two tracks elided (`...` below is not JSON syntax).

```
$ ev-profiler top mutex.pprof --limit 1 --json
{
  "schema": 2,
  "command": "top",
  "recording": {
    "path": "mutex.pprof",
    "format": "pprof",
    "origin_ns": "0",
    "duration_ns": 0,
    "functions": 17,
    "tracks": [
...
      {
        "number": 2,
        "name": "delay",
        "kind": "aggregate",
        "unit": "time",
        "event": "delay",
        "process": null,
        "pid": null,
        "tid": null,
        "samples": 3,
        "marks": 0,
        "weight": 38340110,
        "extent_ns": null,
        "cpu": null
      }
    ],
    "preferred": 2,
    "notes": [
      "Period (raw): 1 count of contentions."
    ],
    "pprof": {
      "capture_time_unix_ns": "1797771990692426000",
      "capture_duration_ns": null,
      "period": 1,
      "period_type": "contentions",
      "period_unit": "count"
    },
    "pprof_mappings": {
      "entries": [
        {
          "module": "workload",
          "build_id": null
        }
      ],
      "omitted": 0
    }
  },
  "selection": {
    "tracks": [
      2
    ],
    "compatible": [],
    "kind": "aggregate",
    "unit": "time",
    "event": "delay",
    "range": [
      0,
      38340110
    ],
    "explicit": false,
    "samples": 3,
    "marks": 0,
    "weight": 38340110,
    "filter": null,
    "during": null,
    "windows": null
  },
  "functions": {
    "sort": "own",
    "count": 17,
    "rows": [
      {
        "name": "sync.(*Mutex).Unlock",
        "module": "workload",
        "file": "sync/mutex.go",
        "line": 64,
        "own": 38324111,
        "total": 38324111
      }
    ]
  }
}
```
The row describes a function's two costs relative to `selection.weight`, not to wall-clock duration. `count` says how many rows qualify; `rows` contains only the requested limit.

## Envelope

Every result has integer `schema: 2` and string `command` (the default is `summary`). Remaining members depend on the command:

| Query | Payload |
| --- | --- |
| `summary`, `top` | `recording`, `selection`, `functions`; summary also includes optional `presentation` or `multi_window_presentation` |
| `presentation` | `recording`, `presentation` (null or whole-recording diagnostics), optional `multi_window_presentation`, no selection |
| Grouped `top` | `recording`, `selection`, `groups` |
| `tree`, `callers`, `stacks` | `recording`, `selection`, matching result member |
| `spans` | `recording`, `spans`; no selection |
| `spans --during` | `recording`, `selection`, `occurrences` |
| `diff` | `before` and `after` (each `recording` and `selection`), `diff` |
| `formats` | `formats` array of names |

### Presentation feedback

When available, `presentation` has the counts `draws`, `on_time`,
`late`, `dropped`, `missing`, `unsubmitted`, `no_interval`,
`displayed`, `long_gap_count`, `longest_late_run`, and
`worst_late_refreshes`. Optional `repeated` and `not_dispatched` are
null if the writer did not provide enough information. `behind_target`
and `age_at_display` are null or objects of exact refresh ratios
(`p50`, `p95`, `max`, each an object of signed integer `lag_ns` and positive integer `interval_ns`). Text rounds the ratios to three decimal places.

`long_gaps` contains at most ten rows sorted longest first, then
earliest. Each has signed normalized `start_ns` and `end_ns`,
unsigned `span_ns` and `interval_ns`, nullable `serial`,
`verdict` (a snake-case string, or `{"late":N}`), nullable signed
`render_from_target_ns`, and the number of draws `between`.
These are display feedback values, not selected CPU samples.

Opt-in EV UI multi-window recordings use `multi_window_presentation` instead
of the legacy single `presentation` object (omitted from summary, null from
`presentation`). It contains integer `origin_ns` (the common source clock),
boolean `incomplete` and `windows` (two to four explicitly selected windows,
in selection order). Each window has `window_id`, `draws`, `overflow`,
`evicted`, `incomplete`, nullable `presentation` using the same shape as
above, and nullable `observed_overlap`. A selected window with no rows or
incomplete/overflow/evicted feedback has unknown presentation, not zero.
A top-level incomplete capture invalidates cross-window overlap for every
window, but an independently complete window can retain its own presentation
verdicts.
For multi-window draws a non-null next request is known true, while a
null request is known false when a valid paired work hull proves the frame
finished; otherwise it is unknown. A zero refresh interval cannot establish
lateness, even when its observed work hull and display receipt are valid.

`observed_overlap` contains `draws_with_overlap`, `sum_ns`, `max_ns`, and
nullable `max_frame_seq` (global one-based frame identity; null if no
positive overlap). For each receiving draw the query intersects its
[target, dispatch) with earlier selected other-window [build, render-end)
work hulls on the same UI thread. Only disjoint, chronologically complete
hulls are counted; nested, missing or incomplete timing yields null. A
zero means no overlap observed among the captured selected windows, not
an absence of contention elsewhere. `sum_ns` sums overlaps across draws,
not unique thread occupancy; it is an exact unsigned 128-bit integer,
whereas each draw’s maximum is an unsigned 64-bit integer. It is an upper bound on *observed earlier
work hulls*, not proof of CPU time, causality or physical FPS.

### Recording and track metadata

| `recording` field | Type | Interpretation |
| --- | --- | --- |
| `path`, `format` | String | Input as supplied (`-` for stdin), normalized format name |
| `origin_ns` | String | Original-clock instant for normalized time zero |
| `duration_ns` | Integer | Normalized-clock extent, zero for untimed data |
| `functions` | Integer | Distinct logical function identities in recording (including span/mark names) |
| `tracks` | Array | Tracks in recording order |
| `preferred` | Integer/null | Number of the track that the format prefers. For a Firefox file with spans it is always given: the thread that would be the default without them, or the first markers track of a thread that has no other |
| `notes` | String array | Reader observations and limitations |
| `pprof` | Object, omitted for other formats | Informational capture metadata from the pprof message |
| `image_catalog` | Object, omitted when no image definitions were read | Advisory Instruments or sample report image identity metadata |
| `pprof_mappings` | Object, omitted when no mapping definitions were read | Advisory pprof mapping identity metadata |
| `sample_period_ns` | Integer, omitted when unknown | Declared macOS sample interval in nanoseconds (not a measured clock) |

When comparing two macOS sample reports with known unequal declared intervals, `diff.sample_period_mismatch` has `before_ns` and `after_ns`. It does not normalize counts, change rows or establish CPU time. Equal or unknown intervals omit the diagnostic.

For pprof comparisons, the existing `before.recording.pprof` and
`after.recording.pprof` headers expose the recorded period, type and unit.
Text and Markdown comparisons disclose unequal positive periods when both
retained valid names match. JSON preserves the independent recording headers
without a derived comparison member. This context is whole-capture metadata,
not selected sample weights or proof of comparable capture conditions.

When an explicit pprof label predicate is used, `recording.pprof.label_filter`
contains `key`, `value`, `labelled` (input messages with labels), `matched`, `discarded`, and `unresolved` (a subset of
discarded). Counts refer to input sample messages, not the number of positive
measurements on the selected track. Query weights/percentages describe the
imported subset. Capture duration, period, and mapping catalog still describe
the whole input. For `--pprof-keep-num-label`, `value` is a canonical exact signed decimal string and an additional `numeric_unitless: true` distinguishes it from a string label predicate; this preserves all signed 64-bit integers without JSON floating-point rounding. The member is absent in ordinary imports.


The optional `ev-profiler-pprof-weights` companion returns `schema`, `command`,
`sample_messages` (raw Sample messages), `rows` and a scope `note`. Each
row contains `sample_type_number` (one-based raw declaration index),
`sample_type`, `raw_unit`, `positive_messages`, `negative_messages`,
`zero_messages`, `positive_weight`, `negative_magnitude` and
`net_weight`. The three weight fields are exact decimal **strings** in
the declared unit: nonnegative positive total, nonnegative negative
magnitude, and signed algebraic net. Message counts partition all input
Sample messages for each measurement. Rows remain separate even with
duplicate names. A declared sample-free input gives zero counts and
totals, not an inferred capture or a valid zero-weight stack profile.
No stack or label content is resolved, no period scaling is applied.
Optional `capture_time_unix_ns` and `capture_duration_ns` are exact decimal
strings for the recorded nonzero signed Unix time and positive duration.
Missing, zero, duplicate, or structurally valid non-varint fields are
omitted; negative durations are unknown. These fields belong to the whole
recording, including empty files. They do not identify the capture mode,
establish an elapsed time axis or guarantee chronological ordering of
merged profiles. Optional `recorded_period` contains a positive declared
`value` (exact decimal string), `raw_type` and `raw_unit`. All three are
omitted as a tuple if a type/value is missing, ambiguous, malformed,
nonpositive, or outside the label/retained-text limits. The tuple is
reported as declared, without unit conversion or any scaling of weights.
It is not evidence of capture mode, actual cadence, coverage or a
particular producer.

The separate `pprof-num-labels` command returns a top-level object with
`schema`, `command`, `label_key`, `sample_type` (selected raw name),
`sample_type_number` (one-based raw index, not normalized track number),
`unit`, `total`, `matched`, `unmatched`, `unresolved`, `zero_messages`,
`negative_messages`, `count` (all eligible distinct values) and `rows`.
Each total is an object with `messages` and `weight` (positive selected
measurement in base units); matched, unmatched and unresolved partition
both message counts and weights. Each row has `value` (exact signed
64-bit decimal string), `messages`, and `weight`; row limits do not
change any totals. Rows with zero selected weight can still be present.
Only the selected label key is exposed; no profile or stack model is
constructed.

For Instruments, `recording.image_catalog.entries` lists binary definitions as they close (references do not produce new rows). For macOS sample reports, it lists recorded image rows from the optional Binary Images footer; architecture is null because the process architecture is not per-image. Only the first 1,024 nonblank footer rows are parsed; malformed or unretained rows increase omitted. Each includes `module` (recorded image name, not path), `mach_o_uuid` (canonical uppercase nonzero UUID or null), and `architecture` (recorded ASCII architecture label or null). Invalid, missing or ambiguous identity values remain unknown. Different definitions with identical module names are not deduplicated. At most 1,024 entries and 1 MiB of their text are retained; `omitted` counts definitions not retained. This catalog does not link individual samples to images, change attribution, verify local binaries, or expose image load addresses or paths. It gives you the recording's reported identity; it cannot prove that any local executable or dSYM matches.

For pprof, `recording.pprof_mappings.entries` lists mapping definitions in file order, including those not referenced by any sample. Each contains `module` (recorded UTF-8 path basename up to 4,096 bytes or null) and `build_id` (opaque recorded UTF-8 text up to 256 bytes without control characters, or null for unknown/invalid). No build-ID namespace or architecture is inferred. Different definitions with the same basename are retained separately. Only the first 1,024 definitions are considered, with a further 1 MiB text cap; `omitted` counts all definitions not retained. Invalid string-table indices or invalid UTF-8 in this advisory metadata do not create new import errors. This is not an address map or verified artifact identity. Mapping filename directories and addresses are not copied; opaque build IDs and module labels can still contain sensitive text, so treat them as raw recording metadata. No artifact access or measurement changes are introduced.

For pprof, `recording.pprof.capture_time_unix_ns` is the recorded nonzero signed Unix timestamp as a decimal string, omitted for unknown (absent, zero, duplicate or structurally valid non-varint wire type). This preserves exact nanoseconds beyond JavaScript's safe integer range. Go's runtime records the builder's start time. The pprof merge operation combines headers: when timestamps are all known it keeps the earliest, but missing timestamps can change or erase the result. This metadata does not establish a single interval, chronological sample order, or a process identity. No normalized clock is created. `recording.pprof` also has `capture_duration_ns` and `period` (positive
integers or null for missing/nonpositive values), plus `period_type` and
`period_unit` (raw text for a positive period, or null if unknown or outside the text budget).
Period is expressed in its own unit; a heap period may be bytes. This is
not the normalized clock: aggregate `recording.duration_ns` remains zero,
and ranges still require timestamps. In a diff, each recording has its own
metadata. A pprof file may combine captures; these informational fields
do not establish a wall-clock interval or a uniform sample schedule. CPU
weights already include the measured sample costs, so do not multiply by
the period again. No selection, ranking or utilization calculation changes.

Each `tracks` object:

| Field | Type | Interpretation |
| --- | --- | --- |
| `number`, `name` | Integer, string | One-based track number and name |
| `kind` | String | `points`, `intervals`, `aggregate` |
| `unit` | String | `time`, `samples`, `bytes`, `count` |
| `event` | String/null | Measurement type when known; `markers` for spans of Firefox interval markers |
| `process`, `pid`, `tid` | String/null, integer/null, integer/null | Recorded thread identity |
| `samples`, `marks`, `weight` | Integer | Whole-track sample count, mark count and sum of weights |
| `extent_ns` | `[start,end]`/null | Timed sample and mark extent, otherwise null |
| `cpu` | Object/null | Reported thread CPU time (`raw_ns`, `attributed_ns`, `missing` number of absent values); not a cost |

### Selection

| Field | Type | Interpretation |
| --- | --- | --- |
| `tracks`, `compatible` | Integer arrays | Selected track numbers and unselected tracks with compatible kind/unit/event |
| `kind`, `unit`, `event` | Same as track | Measurement being queried |
| `range` | `[start,end]` integers | Half-open normalized time bounds, or `[0,weight]` for aggregate tracks |
| `explicit` | Boolean | `--range` was supplied |
| `samples`, `marks`, `weight` | Integer | Selected sample count, marks and denominator. Stack filters affect samples and weight, not marks. |
| `filter` | Object/null | `focus`, `ignore` strings/null and pre-filter `samples`, `weight` |
| `skip` | Object, only with `--skip` | `frames`: one object per option in the order given, `{"module":TEXT}` or `{"function":TEXT}`; `functions`: matching functions of the recording; `weight`: the part of the selected weight whose innermost frame was left out. A stack without any frame left is a function named `[skipped]`, and in `groups` and a grouped `diff` a group of that name, without `line`. Its rows and stack frames have `"skipped": true`, which is absent everywhere else, also for a recorded function, module or file of that name. It is not part of `diff.unknown`, and `source_line_evidence` and `inline_evidence` hold its weight in `skipped`, a member that is absent when zero, and not in the unknown ones. Their `moved`, also absent when zero, is the own weight that went to a caller: it is part of the observed, symbol, unknown or leaf weights and not one more, and has the line or inline evidence of the caller, if any. A `diff` by `observed-line` has it as `diff.moved`, with `before` and `after`. |
| `during` | Object/null | Span selection metadata below |
| `windows` | Object/null | Time coverage metadata below |

The `during` object has `name`, `file` (optional span-file path), `anchor_ns` (`[there,here]` or null), `tracks` (span-source track numbers), `occurrences` (available), `chosen` (selected), and choice options `numbers`, `longer_ns`, `label`, `slowest` (null when absent). `other_thread` is true when no track was named and the default track is of another thread than the spans, because no thread with these spans is known to have timed stacks; it is false when the ids leave open that they are one thread: one is missing or 0, and no other differs. False does not confirm that they are one thread. Anchors are original-clock times, negative when a clock starts below zero, not offsets from normalized origin.

The `windows` object has:

| Field | Meaning |
| --- | --- |
| `count`, `time_ns` | Window count and combined nonoverlapping length |
| `sampled` | Windows containing samples |
| `empty` | No samples, but inside selected tracks' first-to-last-sample extent |
| `unrecorded` | No samples and outside that extent |
| `outside` | Chosen span occurrences entirely outside the selected range, not included in count |
| `samples`, `weight` | Counts and weight across windows before stack filtering |
| `ranges_ns` | Ordered half-open `[start,end]` window pairs |

## Result members

A function row contains `name`, `module`, `file`, `line`, alongside its costs or depth. Address-derived functions also include `address`: `absolute` (e.g. an unknown memory address) or `build_offset` (file offset in a known build). A literal function named `0x42` does not have that field. The made-up function of stacks that `--skip` left nothing of has `skipped`: `true`. Physical stack rows retain recorded source sites; logical query rows hold function definition identity.

| Member | Fields and row layout |
| --- | --- |
| `functions` | `sort` (`own`/`total`/`name`), `count` eligible functions (own cost in summary, any cost in top), `rows`: function fields plus `own`, `total`; `matching` only with `top --function`: `name_contains` and `own`, the sum for all `count` functions |
| `groups` | `by` (`module`/`file`/`line`), `sort`, `count`, `rows`: `name` (empty when unknown), distinct logical `functions`, `own`, `total`; line groups include `line` (zero if file or line unknown); the group of stacks that `--skip` left nothing of has `skipped`: `true` and no `line` |
| `tree` | `min_weight`, `depth`, `count` paths with cost, `omitted`, `rows`: function fields plus `depth`, `own`, `total`, `omitted` |
| `callers` | `min_weight`, `depth`, `omitted`, `rows`: function fields plus `depth`, `weight` (starting function own cost under this chain), `omitted`; `without_own_cost` only when no starting function has own cost: how many matching functions have inclusive cost |
| `stacks` | `count` paths with own cost, `rows`: `own`, `frames` (function objects leaf-first), `omitted` frame count |
| `spans` | `total` eligible names, `names`: `name`, `tracks`, `occurrences`, `time_ns`, `shortest_ns`, `longest_ns` |
| `occurrences` | `total` chosen occurrences, `rows`: `number`, `track`, `range_ns`, `label` string/null, `samples`, `weight` (pre-filter) |

Tree and caller rows are depth-first, starting at depth zero; the nearest earlier row of smaller depth is a row's parent. Tree root `(all)` from text is not a JSON row. The cut is applied to the selected query, not the recording.

### Comparison

`diff` has `sort` (`share`/`weight`), `cost` (`own`/`total`), `aliases` pairs `[OLD,NEW]`, `changed`, `unchanged`, and `rows`. Each row has `name`, `module`, `before` and `after` cost objects (`own`, `total`), `status` (`changed`/`new`/`gone`), and optional `address` or `skipped`. Both cost types are always included, regardless of the chosen ranking. Rows and counts follow the selected cost and sorting measure; the module is the aliased module key. Default function comparisons omit `by` and `unknown`.

With `--each`, `diff.each` has `before` and `after`, each with `counted` (the occurrences that the weights of this side are divided by), `left_out` (chosen ones outside the range or the recorded samples) and `overlapping` (counted ones that start while an earlier one is open). It is absent without the option. Weights, rows and totals stay exact sums: the mean of a cost is `cost / counted`. With `sort` `weight`, rows are then ranked by the change of the mean, and `changed` and `unchanged` count by it.

```
$ ev-profiler diff mutex.pprof block.pprof --limit 1 --cost total --json
...
  "diff": {
    "sort": "share",
    "cost": "total",
    "aliases": [],
    "changed": 30,
    "unchanged": 0,
    "rows": [
      {
        "name": "sync.(*Mutex).Unlock",
        "module": "workload",
        "before": {
          "own": 38324111,
          "total": 38324111
        },
        "after": {
          "own": 0,
          "total": 0
        },
        "status": "gone"
...
```
Grouped comparisons add `by` (`module`/`file`). The row name is the group key (empty if unknown), module is empty, and grouped comparisons omit address diagnostics. If either selection has a frame with unknown key, `unknown` contains `before` and `after` own/total costs including unchanged and omitted groups. These inclusive costs deduplicate matching stacks.

```
$ ev-profiler diff mutex.pprof block.pprof --by file --limit 1 --json
...
  "diff": {
    "by": "file",
    "sort": "share",
    "cost": "own",
    "aliases": [],
    "changed": 4,
    "unchanged": 8,
    "rows": [
      {
        "name": "sync/mutex.go",
        "module": "",
        "before": {
          "own": 38324111,
          "total": 38324111
        },
        "after": {
          "own": 38254885,
          "total": 38254885
        },
        "status": "changed"
...
```
When comparing with `--by observed-line`, `diff.by` is `"observed-line"`.
Each observed row has a recorded file in `name` and positive integer `line`;
the unobserved row has empty `name` and no `line`. Symbol-derived locations
are unobserved. Existing `diff.unknown` describes that bucket even if
unchanged or undisplayed; its absence means zero unobserved weight. Shares
use each entire selection's weight, including unobserved weight. Real
inclusive costs are included, but only own cost is compared. Exact matching
coordinates are not evidence of verified source or build identity.
The ordinary function comparison and top's mixed `--by line` are unchanged.

When grouping with `--by origin`, names are `named`, `build_offset`, and `absolute`, reflecting the retained symbol label origin. Own weights partition the selected measurements; total costs count a stack once per visited category. Named includes generated or missing-stack labels and does not establish verified source or code identity. A comparison groups by these categories rather than matching addresses or function names; a change may reflect symbolization. Module aliases are not accepted.

For function comparisons, optional `diff.coalesced_named_groups` contains `before` and `after` counts of named comparison keys combining multiple distinct active model symbols (inclusive cost greater than zero; after aliases; includes unchanged and undisplayed groups). A displayed affected row has `coalesced_symbols` booleans `before` and `after`. The diagnostic is absent when no such key exists or when explicitly grouping; address-derived symbols are excluded. Multiple physical sites of one model symbol do not qualify. This is a warning about the existing name-based comparison, not a count of lost raw symbols or proof of machine-code identity. It preserves weights and matching.

For function comparisons, optional `raw_addresses` counts distinct absolute-address groups across selections, including unchanged and omitted groups (absent when zero). Their rows have `address: absolute`. An offset in a known build has `address: build_offset` and includes the offset and build ID in its name; it does not count toward `raw_addresses`. Optional `other_builds` counts such rows absent from the other side when that side has cost in a different build of the same module (absent when zero). Address similarity is not proof of identical code.

When both recordings have catalogs of the same format, `diff.recorded_identity_context` describes whole-recording advisory metadata, independent of selection, row limit, grouping or aliases. `source` is `pprof_build_id`, `instruments_uuid_architecture`, or `sample_mach_o_uuid`; `omitted_before` and `omitted_after` are the catalog omission counts. If either is nonzero, `shared_basenames` is null rather than guessing about omitted definitions. Otherwise it has `equal_reported_identity` (count), `different_reported_identity` (sorted list of shared basenames), and `unresolved` (count). Exact recorded identifiers are compared only for nonempty basenames with one unambiguous known identity on each side (duplicate equal entries are permitted; Instruments requires both reported UUID and architecture, while sample compares the reported UUID alone and does not claim architecture identity). Missing or conflicting values are unresolved; basenames present only on one side are not compared. Absence, equality or zero differences is not evidence of identical artifacts or selected frame identity. No local files are opened and existing function/group matching and weights are unchanged.


## Truncated results

| Result | Omitted information |
| --- | --- |
| Functions/groups/stacks | `count` total eligible rows; return prefix in `rows` |
| Spans/occurrences | `total` eligible rows |
| Diff | `changed` possible changed rows; `unchanged` never emitted |
| Tree/callers | `omitted` object `{count, weight}` for omitted children and their total costs (caller weight for callers); same object beside rows for outermost level |
| Individual stack | `omitted` integer beyond selected depth |

`--limit 0` removes the row count limit; tree/callers may still be cut by depth and minimum.

## Compute shares without overflow

Divide a cost by the corresponding `selection.weight`. The CLI computes hundredths of a percent half-up as `(cost * 10000 + weight / 2) / weight` using sufficiently wide arithmetic. Nonzero tiny values and values just below 100% have special display rules in text; JSON gives the inputs, not formatted percentages. Zero denominators have no share. All function own costs sum to selection weight; inclusive costs overlap and cannot be summed as a decomposition.

For a diff with before weight `B`, after weight `A`, and row costs `b`, `a`, its weight change is `a-b` and share change is `a/A-b/B`. Use wide signed or arbitrary-precision arithmetic for products: sign is the sign of `a*B-b*A`, magnitude divided by `A*B`. The products can exceed 64 bits. Convert to percentage points for display. If either denominator is zero, share comparison is undefined.

## Marks

`marks FILE --json` returns the recording plus a `marks` object rather
than a cost selection. `tracks` names the selected one-based clocked
tracks; `range_ns` is the clipped half-open range on the normalized
clock. `total` counts all marks in that range before the row limit, and
`rows` are in chronological order (track number then original per-track
order for ties). Each row has `at_ns`, `track`, raw `name`, and `module`
(the recorded event category or module, empty if absent). On a tagged
Go log instant with a valid recorded task ID, a row optionally adds
`go_task_id` as unsigned decimal text (not a floating-point number).
Background/no-task sentinel values are preserved literally. No sample,
weight, duration, or inferred task relationship is implied. Add decimal `recording.origin_ns` to
`at_ns` using an integer-capable parser when precise absolute timestamps
are needed. When `--go-task ID` is specified, the marks object includes
optional `go_task` as the normalized decimal string. Its total and row
scope are filtered to that exact recorded ID, including zero matches.

```json
{"marks":{"tracks":[1,2],"range_ns":[0,1000],"rows":[{"at_ns":250,"track":2,"name":"phase=sent","module":"go.log"}],"total":1}}
```
