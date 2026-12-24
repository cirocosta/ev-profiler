# The JSON form

With `--json` a command prints its answer as one JSON object and a line
feed on standard output. Every command takes the option but `folded`,
`report` and `help`. The object holds what the text form holds, exactly:
integers where the text rounds, raw names where the text replaces
characters, and members that the text has no room for, such as the file
and line of a function. [cli.md](cli.md) describes the commands and
their options, and [model.md](model.md) the tracks, samples, spans and
costs that the members count. A failure prints no JSON: standard output
stays empty, standard error gets one line of text, and the exit status
is 1 or 2.

## What a consumer can rely on

This is schema 2, and `schema` says so in every object. Schema 2
separates observed perf frame sites from logical functions: function
counts, function rows, tree paths, and caller chains no longer split
at source lines. Physical stack rows retain their observed locations;
file/line group function counts refer to distinct logical functions.
The layout and meaning of other formats' answers are unchanged.

- A member is not renamed or removed and does not change its meaning
  under schema 2; such a change raises the number. Members may be added
  to any object without a change of `schema`, so ignore the members that
  you do not know.
- Every number is an exact integer: nanoseconds for a time (members that
  end in `_ns`, and weights of unit `time`), bytes for unit `bytes`,
  counts for the rest. There is no floating point value; a share is for
  the reader to compute. A weight is an unsigned 64-bit integer, so read
  it with care where numbers are doubles. `origin_ns` is a 128-bit
  integer and is written as a string.
- Strings are raw. The names of tracks, functions, modules and files,
  the labels and the notes are as the recording has them, control
  characters included. Make them safe before you print them.
- `null` means that a thing is not known or was not asked for. An
  unknown `module` or `file` is the empty string and an unknown `line`
  is 0.

## A complete example

One of the two tracks is cut, at the line `...`. Nothing else is cut.
The file is in `crates/import/tests/fixtures/pprof/`.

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
      "Sampled every 1 count of contentions."
    ]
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

## The envelope

Every object starts with `schema` (the integer 2) and `command` (the
name of the command, `summary` when none was named). What follows
depends on the command:

| Command | Members |
| --- | --- |
| `summary`, `top` | `recording`, `selection`, `functions` |
| `top --by module`, `top --by file`, `top --by line` | `recording`, `selection`, `groups` |
| `tree`, `callers`, `stacks` | `recording`, `selection`, and `tree`, `callers` or `stacks` |
| `spans` | `recording`, `spans`. No selection is made |
| `spans --during NAME` | `recording`, `selection`, `occurrences` |
| `diff` | `before`, `after`, each an object of `recording` and `selection`; then `diff` |
| `formats` | `formats`, an array of the format names |

### `recording`

| Member | Type | Meaning |
| --- | --- | --- |
| `path` | string | the path as given; `-` for standard input |
| `format` | string | the name of the format, as `ev-profiler formats` prints it |
| `origin_ns` | string | the time on the clock of the file at which the recording clock is 0, as a decimal integer. `--anchor` takes times of that clock |
| `duration_ns` | integer | the length of the recording clock; 0 when no track has a clock |
| `functions` | integer | how many distinct functions the recording names |
| `tracks` | array | one object for each track, in the order of the recording |
| `preferred` | integer or null | the number of the track that the format prefers |
| `notes` | array of strings | what the reader of the format has to say, such as what it skipped. The text form prints them in `summary` only |

A track:

| Member | Type | Meaning |
| --- | --- | --- |
| `number` | integer | from 1; what `--track` takes |
| `name` | string | the name of the track |
| `kind` | string | `points`, `intervals` or `aggregate` |
| `unit` | string | `time`, `samples`, `bytes` or `count`: what `weight` counts |
| `event` | string or null | what was measured, when the recording says so |
| `process`, `pid`, `tid` | string, integer, integer, or null | the thread that the track is of |
| `samples`, `marks` | integer | how many records and marks the whole track holds |
| `weight` | integer | the sum of the weights of the whole track |
| `extent_ns` | `[start, end]` or null | where its samples and marks lie on the recording clock; null without a clock |
| `cpu` | object or null | CPU time that the recording reports for the thread: `raw_ns`, all that it reports; `attributed_ns`, the part that belongs to the samples of the track; `missing`, how many values it left out. [formats.md](formats.md) says which formats have it |

### `selection`

| Member | Type | Meaning |
| --- | --- | --- |
| `tracks` | array of integers | the numbers of the selected tracks |
| `compatible` | array of integers | tracks that are not selected and have the same kind, unit and event |
| `kind`, `unit`, `event` | as in a track | of the selected tracks |
| `range` | `[start, end]` | the bounds of the selection in nanoseconds on the recording clock, `end` not included; on tracks without a clock, 0 and their weight |
| `explicit` | boolean | whether `--range` was given |
| `samples`, `marks`, `weight` | integer | what the selection holds, after the filter. `weight` is the whole of every share |
| `filter` | object or null | with `--focus` or `--ignore`: the two texts as `focus` and `ignore` (each a string or null), and `samples` and `weight`, what the selection held before the filter |
| `during` | object or null | with `--during`: the span and the choice among its occurrences |
| `windows` | object or null | with `--during`: the windows of the selection and what they hold |

`during` holds `name`; `file` and `anchor_ns`, the path and the
`[there, here]` of `--spans` and `--anchor`, or null; `tracks`, the
numbers of the tracks whose occurrences were used, in `file` when there
is one; `occurrences`, how many they hold; `chosen`, how many the choice
kept; and the choice as given, each null when it was not: `numbers`,
`longer_ns`, `label`, `slowest`.

`windows` holds `count`; `time_ns`, their length together; `sampled`,
the windows that hold a sample; `empty`, those that hold none between
the first and the last sample of the selected tracks; `unrecorded`,
those that hold none before the first or after the last; `outside`, the
chosen occurrences that do not reach into the selection and are not
among `count`; `samples` and `weight`, what the tracks hold of the
windows before the filter; and `ranges_ns`, every window as
`[start, end]` in order. This is the text form's `Coverage` line.

## The answers

A function is the four members `name`, `module`, `file` and `line`. In a
row they stand beside the costs, not in an object of their own. A
function whose name is an address that no symbol was found for has a
fifth, `address`: `"absolute"` for an address in memory, such as
`0x1047c3f20`, and `"build_offset"` for an offset in a build, such as
`+0x197be1 (build 3f2a9c1e)`. A function that its author named `0x42`
has no such member.

| Member | Holds |
| --- | --- |
| `functions` | `sort` (`own`, `total` or `name`); `count`, the functions that qualify: those with a cost of their own in `summary`, those with any cost in `top`; `rows`, each a function with `own` and `total` |
| `groups` | `by` (`module`, `file` or `line`); `sort`; `count`, the groups with a cost; `rows`, each `name` (empty when not known), `functions` (how many of its functions have a cost), `own`, `total`; line groups also include `line` (0 if unknown or the file is unknown) |
| `tree` | `min_weight`, the weight that `--min` stands for; `depth`, the levels allowed; `count`, the paths with a cost; `omitted`; `rows`, each a function with `depth` (0 is an outermost caller), `own`, `total`, `omitted` |
| `callers` | `min_weight`; `depth`; `omitted`; `rows`, each a function with `depth` (0 is a starting function, 1 its caller), `weight`, `omitted` |
| `stacks` | `count`, the call paths with a cost of their own; `rows`, each `own`, `frames` (functions, the leaf first) and `omitted` |
| `spans` | `names`, each `name`, `tracks`, `occurrences`, `time_ns`, `shortest_ns`, `longest_ns`; `total`, how many names there are |
| `occurrences` | `rows`, each `number`, `track`, `range_ns` (`[start, end]` on the recording clock), `label` (string or null), `samples`, `weight`; `total`, how many chosen occurrences there are |
| `diff` | `sort` (`share` or `weight`); `cost` (`own` or `total`); `aliases`, an array of `[OLD, NEW]`; optional `by` (`module` or `file`), optional `unknown` (costs without the grouping key), `changed`, the functions or groups whose cost changed in the measure of `sort`, and `unchanged`, the others; `raw_addresses` and `other_builds`, counts that are absent when zero (below); `rows`, each `name`, `module`, `before` and `after` (each `own` and `total`), `status` (`changed`, `new` or `gone`), and `address` (`absolute` or `build_offset`) when the name was made from an address |

The rows of `tree` and `callers` are in depth-first order: the parent of
a row is the nearest row above it with a smaller `depth`. The selection
itself, `(all)` in the text, is not a row of `tree`. A row of `callers`
has in `weight` the own cost of the starting function that was observed
under that chain. In `occurrences`, `samples` and `weight` are what the
selected tracks hold of the occurrence, before the filter. In `diff`, a row
has both costs of both sides whatever `--cost` says. The order of the
rows, `changed` and `unchanged` refer to the cost named by `cost`.
By default `diff` compares functions, omits `by` and `unknown`, and
uses the module after `--alias` in `module`.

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

With `--by`, `diff.by` identifies the grouping key. The row's `name` is
the module after aliases or the recorded file path. An empty `name`
means the key is unknown. The row's `module` is always empty. A stack
contributes to each group's `total` once. Grouped comparisons omit
`raw_addresses` and the row's `address`.

If either selection has a frame without the key, `diff.unknown` gives
the costs of that group even when its row is unchanged or beyond the
limit. Both `before` and `after` hold `own` and `total`, as in a row.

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

## What was left out

`--limit`, `--min` and `--depth` cut rows, and each answer says how much
it cut. `--limit 0` asks for every row.

| Answer | How to know what is missing |
| --- | --- |
| `functions`, `groups`, `stacks` | `count` is the number of rows there are; `rows` holds the first of them |
| `spans`, `occurrences` | `total` is the number of rows there are |
| `diff` | `changed` is the number of rows there are; `unchanged` functions or groups are never rows |
| `tree`, `callers` | `omitted` in each row is `{"count", "weight"}`: its children that are not rows and the sum of their totals (in `callers`, of their weights). `omitted` beside `rows` is the same for the outermost level |
| a row of `stacks` | `omitted` is an integer: the frames further out than `--depth` |

## Computing a share

A share is a cost over `selection.weight` of the same object: `own`,
`total` or `weight` of a row, in the unit `selection.unit`. In the
example above, `sync.(*Mutex).Unlock` has 38324111 of 38340110
nanoseconds, which the text prints as `99.96%`. The text form rounds
half up in integers, `(cost * 10000 + weight / 2) / weight` hundredths
of a percent, and a reader that wants the same digits does the same.
The `own` costs of all functions add up to `selection.weight`. Totals
include callees, so they overlap and do not add up.

For function comparisons of pprof, `perf script` and macOS `sample`
recordings, `diff.raw_addresses` counts the distinct absolute
address groups across the two selections, including unchanged and omitted
groups. It is absent when zero. Rows for these groups have
`"address": "absolute"`. A function literally named `0x42` has no such
field. Two recordings can load the same code at different addresses, or
different code at the same address. A row identified by a file offset
and a build ID has `"address": "build_offset"`. The name includes both
values. These rows do not contribute to `raw_addresses`.
`diff.other_builds` counts the rows of this kind whose build the other
selection has no cost in, while it has a cost in another build of the
same module: they have no match there. It is absent when zero.

In `diff` the two wholes are `before.selection.weight` (`B`) and
`after.selection.weight` (`A`). For a row with costs `b` and `a`, the
change is `a - b` and the change in share is `a/A - b/B`. Its sign is
the sign of `a*B - b*A`, and its size is that number over `A*B`. The
products can pass 64 bits. When `B` or `A` is 0 there is no share.
