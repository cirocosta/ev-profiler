# Import: Instruments Time Profiler XML and `.trace` bundles

Two inputs, one decoder. A Time Profiler table exported by
`xctrace export` as XML is decoded directly. An Instruments `.trace`
bundle is first exported by running `xctrace`, and the output goes
through the same decoder.

Rule ids are stable. Tests cite them as `XML-n` and `TRACE-n`.
`import-detect.md` says how an input gets here: a payload whose first
byte is `<` (DETECT-25), or a path that is a directory (DETECT-5).

## Summary

| Model concept | Value |
| --- | --- |
| Profile source label | `Instruments` |
| Tracks | one per `thread` definition in the table |
| Track kind | points |
| Track unit | time, in nanoseconds |
| Perf event on track | none |
| Record time | `sample-time`, nanoseconds |
| Record weight | `weight`, nanoseconds |
| Symbol name | frame `name`, or frame `addr` when there is no name |
| Symbol detail | binary name, then source file name and line when present |
| Clock origin | earliest `sample-time` over all tracks |
| Marks, thread CPU deltas, intervals | never |
| Notes | one always, one more when samples lack a backtrace |

A sample is a point with a statistical weight. The weight is never
turned into an interval that lasts until the next sample.

## Model contract this decoder relies on

Everything listed under the same heading in `import-stacks.md` applies
here too (symbol and call path interning, limits, ordering of points,
clock origin, notes, demangling by the model). In addition:

| Property | Value |
| --- | --- |
| Hidden symbol discriminator | A symbol can be interned with an extra key besides (name, detail). Two symbols with equal name and detail but different keys are distinct symbols. The key is not stored in the finished profile and is never printed. This decoder uses the identity of the full source path as the key (XML-31). |
| Zero weight | The model rejects a record with weight 0. This decoder passes that failure through (XML-22). |

## Format facts: the `xctrace export` XML

The decoder depends on these facts about the export. They are stated as
the old code and its tests assume them. See the open questions for what
could not be checked against a real export.

`xctrace export --input X.trace --xpath QUERY` evaluates QUERY against
the trace's table of contents and prints every selected table:

```xml
<?xml version="1.0"?>
<trace-query-result>
  <node xpath="//trace-toc[1]/run[1]/data[1]/table[17]">
    <schema name="time-profile"><col><name>Sample Time</name></col> ... </schema>
    <row> ... </row>
    <row> ... </row>
  </node>
</trace-query-result>
```

- The root is `trace-query-result`. It holds one `node` per selected
  table. A trace with several runs yields several nodes for a query
  that does not pick a run.
- A `node` holds one `schema`, whose `name` attribute is the table's
  schema name, then one `row` per sample.
- A `row` holds one element per column. For the `time-profile` schema
  the columns are `sample-time`, `thread`, `process`, `core`,
  `thread-state`, `weight` and `tagged-backtrace`.
- A column without a value is written as `<sentinel/>`.
- **id/ref deduplication.** The first time a value appears, its element
  carries `id="N"` and the full content. Every later appearance of the
  same value is an empty element of the same name with only
  `ref="N"`. Ids are unique over the whole document, across element
  names. This applies at every level: sample times, weights, threads,
  processes, frames, binaries, paths and whole backtraces.
- Most elements carry the raw value as text and a display string in the
  `fmt` attribute: `<weight id="8" fmt="1.00 ms">1000001</weight>`.
- A `thread` contains its `tid` and its `process`. A `process` contains
  its `pid`.
- A `tagged-backtrace` contains `frame` elements, innermost frame first.
- A `frame` has `name` (the symbol) and `addr` attributes. It may
  contain a `binary` (attributes `name`, `path`, and others) and, when
  debug information is available, a `source` with a `line` attribute
  and a `path` child whose text is the source file path.

A complete row:

```xml
<row>
  <sample-time id="1" fmt="00:00.000.001">9007199254740993</sample-time>
  <thread id="2" fmt="Main (0x1) (demo, pid: 6)">
    <tid id="3">1</tid><process id="4" fmt="demo (6)"><pid id="5">6</pid></process>
  </thread>
  <process ref="4"/><core id="6">0</core><thread-state id="7">Running</thread-state>
  <weight id="8" fmt="1.00 ms">1000001</weight>
  <tagged-backtrace id="9">
    <frame id="10" name="paint&lt;T&gt;" addr="0x123">
      <binary id="11" name="demo" path="/private/bin/demo"/>
      <source line="8"><path id="12">/private/src/a&amp;b.rs</path></source>
    </frame>
    <frame ref="10"/>
    <frame id="13" name="start">
      <binary ref="11"/><source line="20"><path ref="12"/></source>
    </frame>
  </tagged-backtrace>
</row>
```

This is one sample at tick 9,007,199,254,740,993 with weight 1,000,001
on the track `Main (0x1) (demo, pid: 6)`. Its call path, outermost
first, is `start` (detail `demo · a&b.rs:20`), `paint<T>`, `paint<T>`
(detail `demo · a&b.rs:8`).

## XML rules

### Document

**XML-1.** The decoder works on every platform. Only the bundle export
(TRACE rules) needs macOS.

**XML-2.** The input must be valid UTF-8. Leading U+FEFF characters are
ignored. An encoding named in the XML declaration is not honored. Old
wording for the failure: `Instruments exports must be UTF-8`.

**XML-3.** The root element must be `trace-query-result`, and there must
be exactly one root element. Anything else, for example the table of
contents `<trace-toc/>`, is rejected. The message says an xctrace XML
export is expected and contains the export command of XML-39.

**XML-4.** Every child element of the root must be a `node`. Another
element there is invalid XML for this decoder.

**XML-5.** `schema` and `row` elements are only allowed as direct
children of a `node`. Elsewhere they are invalid. Other elements are
allowed anywhere below a `node` and are ignored outside rows.

**XML-6.** A `node` is the Time Profiler table when it has a direct
`schema` child whose `name` attribute is exactly `time-profile`. The
rows read are the direct `row` children that follow that `schema`. If a
node has several `schema` children, the nearest one before a row
decides whether the row is read. The content of `schema` (the column
list) is not read.

**XML-7.** Rows of every other node are skipped without being
interpreted. Their ids are not registered and their references are not
checked.

**XML-8.** Exactly one Time Profiler table must be present.

- None: rejected. The message says there is no symbolicated Time
  Profiler table and contains the export command. A raw `time-sample`
  table is the usual cause.
- More than one: rejected at the second. The message says there are
  multiple Time Profiler tables, tells the user to export one run, and
  contains the export command.

A test pins that both messages, and the one of XML-3, contain
`xcrun xctrace export` and `time-profile`.

**XML-9.** A document type declaration anywhere is rejected. Old
wording: `Instruments XML cannot contain a DTD`. Consequently only the
five predefined entities and numeric character references exist. An
unknown entity such as `&unknown;` in a value that is read is an error.

**XML-10.** At most 32 elements may be open at once. Opening a 33rd is
rejected with the limit message (XML-37). A test pins this with 40
nested, unclosed unknown elements and expects the limit message, not
the truncation message of XML-12.

**XML-11.** Malformed XML is rejected: mismatched or stray end tags,
bad attribute syntax, text other than whitespace outside the root. When
the XML reader itself reports the problem, the message carries the byte
offset where reading stopped and nothing from the input. Old wording:
`invalid Instruments XML near byte N`, or `invalid Instruments XML`.

**XML-12.** A document that ends while elements are still open is
rejected as truncated. Old wording: `truncated Instruments XML`.

**XML-13.** An empty-element tag `<x/>` is the same as `<x></x>`.
Comments and processing instructions are ignored.

### Elements inside a row

**XML-14.** Inside a row of the Time Profiler table, every element is
one of:

| Element | Yields | From |
| --- | --- | --- |
| `sample-time` | time | text: unsigned integer |
| `weight` | weight | text: unsigned integer |
| `tid` | thread id | text: unsigned integer |
| `process` | process label | `fmt` attribute |
| `thread` | a track | `fmt` attribute, child `tid`, child `process` |
| `binary` | image label | `name` attribute |
| `path` | source file | text |
| `source` | source location | child `path`, `line` attribute |
| `frame` | a symbol | `name` and `addr` attributes, child `binary`, child `source` |
| `tagged-backtrace` | a call path, or "no frames" | child `frame`s |
| `sentinel` | missing-value marker | nothing |
| `core`, `thread-state`, `device-session`, `pid` | nothing, ignored | |
| anything else | nothing, see XML-19 | |

**XML-15.** Numbers are read from the element text, trimmed of
whitespace, as unsigned decimal integers that fit in 64 bits. They are
never passed through floating point: 9,007,199,254,740,993 (2^53 + 1)
stays exact. A value that does not parse is rejected. Old wording:
`invalid Instruments numeric field`. Example: a `sample-time` of
`18446744073709551616`.

**XML-16.** The attributes read are `id`, `ref`, `name`, `fmt`, `addr`
and `line`. All others are ignored (`path`, `UUID`, `arch` and so on).
`id`, `ref` and `line` must be unsigned decimal integers that fit in 32
bits, else the document is invalid. Ids may be sparse: `4294967295` is
a valid id. Attribute values are unescaped (`paint&lt;T&gt;` is
`paint<T>`). These checks apply to every element inside a row,
including the ignored ones.

**XML-17.** Definition. A recognized element (the first eleven rows of
the table in XML-14) with an `id` registers its value under that id.
Ids share one namespace over the whole table, whatever the element
name. Registering an id twice is rejected. Old wording:
`duplicate Instruments XML id`. Example: two `frame` definitions with
`id="10"`.

**XML-18.** Reference. A recognized element with a `ref` stands for the
value registered under that id. All of these must hold:

- `ref` is the element's only attribute,
- the element has no content other than whitespace,
- the id was registered earlier in the document,
- it was registered by an element of the same name.

| Element | Failure | Old wording |
| --- | --- | --- |
| `<frame ref="10" id="14"/>` | extra attribute | `conflicting Instruments XML reference` |
| `<frame ref="10" name="other"/>` | extra attribute | same |
| `<frame ref="20"/>`, id 20 never defined | unresolved | `unresolved or mismatched Instruments XML reference` |
| `<frame ref="11"/>`, id 11 is a `binary` | wrong kind | same |

A reference yields exactly the value of its definition. A referenced
thread is the same track. A referenced backtrace is the same call path.

**XML-19.** The four ignored elements and all unrecognized elements
yield nothing, and whatever their children yielded is discarded. Their
ids are not registered, so they can repeat or collide without error.
For the four ignored elements a `ref` is not resolved. For an
unrecognized element a `ref` is resolved like any other, and since its
definition was never registered, it always fails as unresolved. This
asymmetry looks accidental (see open questions). The single-attribute
rule for `ref` (XML-18, first bullet) applies to all of them.

### A row becomes a record

**XML-20.** A row must have, among its direct children, exactly one
`sample-time`, exactly one `weight` and exactly one `thread`. A missing
one is rejected (old wording:
`Instruments sample needs a time, weight and thread`). A repeated one,
or a second `tagged-backtrace`, is rejected (old wording:
`duplicate field in Instruments sample`). Definitions and references
count alike. A row-level `process` is read, checked and not used.

**XML-21.** The record is a point: time is the `sample-time` value,
weight is the `weight` value, both in nanoseconds, on the track of the
row's `thread`.

**XML-22.** A weight of 0 is rejected (model rule). It fails the whole
import.

**XML-23.** Call path. The `frame` children of the row's
`tagged-backtrace` are listed innermost first. The call path given to
the model is the reverse: outermost caller first, sampled leaf last.
Repeated frames stay repeated, so recursion is kept.

**XML-24.** A backtrace may hold at most 1,024 frames. More is rejected
(model depth limit, or the limit message of XML-37).

**XML-25.** Missing stack. The record gets the call path of the single
symbol `[no stack]` (empty detail) when either holds:

- the row has a `tagged-backtrace` with no frames, or
- the row has no `tagged-backtrace` and the last value-yielding child
  of the row is a `sentinel`.

A `sentinel` elsewhere in the row (standing in for another column) has
no effect.

**XML-26.** A row with no `tagged-backtrace` and no final `sentinel` is
rejected. Old wording: `Instruments sample needs a tagged-backtrace`.

Example:

```xml
<row><sample-time>2</sample-time><thread id="23"><process fmt="demo"/><tid>5</tid></thread>
  <sentinel/><weight>2</weight>
  <tagged-backtrace><frame addr="0x123"/></tagged-backtrace></row>
<row><sample-time>4</sample-time><thread ref="23"/>
  <weight>3</weight><sentinel/></row>
```

One track `Thread 5 · demo`, total 5. Record 1: time 0, weight 2, path
`0x123`. Record 2: time 2, weight 3, path `[no stack]`. The second note
of XML-36 is present with the count 1.

### Threads become tracks

**XML-27.** Every `thread` definition creates a new track of kind
points and unit time. A `thread` reference reuses the track of its
definition. Thread identity therefore rests entirely on the export's
id/ref deduplication: two definitions with the same name, or the same
`tid`, are two tracks.

**XML-28.** Track name:

1. Start with the thread's `fmt` attribute. If it is empty or absent,
   use `Thread N` where N is the child `tid` in decimal. If there is no
   `tid` either, the import fails (old wording:
   `Instruments thread needs a name or ID`).
2. If the thread has a child `process` whose `fmt` is not empty, and
   the thread's `fmt` does not contain the text `pid:`, append ` · `
   (space, U+00B7 MIDDLE DOT, space) and the process `fmt`.

| `thread` `fmt` | child `tid` | child `process` `fmt` | Track name |
| --- | --- | --- | --- |
| `Main (0x1) (demo, pid: 6)` | 1 | `demo (6)` | `Main (0x1) (demo, pid: 6)` |
| `渲染 & UI` | none | `demo (6)` | `渲染 & UI · demo (6)` |
| none | 5 | `demo` | `Thread 5 · demo` |
| `main` | none | none | `main` |

**XML-29.** A `thread` with two `tid` children or two `process`
children is rejected. Old wording:
`duplicate Instruments thread identity`.

**XML-30.** Tracks are ordered by the position of their `thread`
definition in the document. A track that ends up without records is
dropped by the model. Processes are not a grouping level: threads of
all processes form one flat list.

### Frames become symbols

**XML-31.** A `frame` definition becomes a symbol:

- **Name**: the `name` attribute. If it is empty or absent, the `addr`
  attribute as written (`0x123`). If both are missing the model rejects
  the empty name.
- **Image**: the child `binary`'s `name` attribute, reduced to the part
  after the last `/` or `\`. The binary's `path` attribute is ignored.
- **Source**: the child `source`. Its file is the text of its `path`
  child, trimmed and unescaped. The displayed file is the part after
  the last `/` or `\`. With a `line` attribute the source text is
  `FILE:LINE`, without one it is `FILE`.
- **Detail**: `IMAGE · SOURCE` (same separator as XML-28) when both
  exist, else whichever exists, else empty.
- **Hidden discriminator**: the full source path, when there is a
  source. Not the base name.

| Frame | Name | Detail |
| --- | --- | --- |
| `name="paint&lt;T&gt;"`, binary `demo`, source line 8 of `/private/src/a&amp;b.rs` | `paint<T>` | `demo · a&b.rs:8` |
| `name="start"`, binary `demo`, source line 20 of the same path | `start` | `demo · a&b.rs:20` |
| `addr="0x123"`, nothing else | `0x123` | empty |
| `name="visit"`, binary `demo`, no source | `visit` | `demo` |

**XML-32.** Full paths never reach the profile. Only base names of
binaries and source files are stored or shown. Two frames `visit` in
`/a/mod.c:12` and `/b/mod.c:12` are two symbols that both display as
`visit`, `demo · mod.c:12`. A path is compared after unescaping, so
`/&#x61;/mod.c` is the same file as `/a/mod.c`, and so is a reference
to its `path` element. A test pins all of this with four rows whose
sources are `/a/mod.c`, `/b/mod.c`, `/&#x61;/mod.c` and a reference to
the first: rows 1, 3 and 4 share one symbol, row 2 has another, and
neither path string occurs anywhere in the profile or in reports made
from it.

**XML-33.** A `source` must contain exactly one `path` and nothing else
that yields a value. Old wording otherwise:
`Instruments source needs a path`.

**XML-34.** Two frame definitions with different ids but equal name,
detail and source path are the same symbol. The `addr` of a named frame
is not kept, so all addresses inside one function are one symbol.

### Clock and order

**XML-35.** Within a track, records are ordered by `sample-time`.
Records with equal time keep document order. The earliest `sample-time`
over all tracks becomes the profile's clock origin and is subtracted
from every record.

Example. The complete row from "Format facts" followed by:

```xml
<row><sample-time>9007199254740992</sample-time><thread ref="2"/>
  <weight ref="8"/><tagged-backtrace ref="9"/></row>
<row><sample-time ref="1"/><thread fmt="渲染 &amp; UI"><process ref="4"/></thread>
  <weight>42</weight><tagged-backtrace ref="9"/></row>
```

| Track | Name | Records (time, weight) | Total |
| --- | --- | --- | --- |
| 1 | `Main (0x1) (demo, pid: 6)` | (0, 1000001), (1, 1000001) | 2,000,002 |
| 2 | `渲染 & UI · demo (6)` | (1, 42) | 42 |

The origin is 9,007,199,254,740,992. The second row of the file sorts
first in track 1. All three records share one call path of three
frames, whose second and third frames are the same symbol.

### Notes

**XML-36.** Every successful import adds the note
`Time Profiler assigns a statistical weight to each point sample.`
When at least one record used `[no stack]` (XML-25), a second note
follows: `Samples without a backtrace appear as [no stack] (N).` with N
the number of such records.

### Limits

**XML-37.** Exceeding any limit below fails the import with one fixed
message that names no input. Old wording:
`Instruments XML exceeds the import limit`.

| What | Limit |
| --- | --- |
| Open elements (nesting) | 32 |
| Attributes on one element inside a row | 32 |
| One attribute value, before unescaping | 65,536 bytes |
| `process` `fmt`, `binary` base name, source base name | 4,096 bytes each |
| Text of one `path` element | 65,536 bytes |
| Sum of all distinct full source paths | 64 MiB |
| `process` definitions + `binary` definitions + distinct source paths | 500,000 |
| Registered ids | 4,000,000 |
| Values pending inside one element (frames of a backtrace, columns of a row) | about 1,056 |

A repeated source path costs nothing: it reuses the slot of its first
occurrence, even when the byte budget is exhausted. A test pins this.

The model's limits apply on top: 1,024 frames per call path, 8,192
tracks, 500,000 symbols, 4,000,000 records, 65,536 bytes per track name
and per symbol, 64 MiB of label text. The detection layer caps the
whole document at 256 MiB.

### Trust

**XML-38.** The document is data only.

| From the XML | Used as | Never |
| --- | --- | --- |
| `sample-time`, `weight`, `tid` | bounded integers | |
| `fmt` of `thread` and `process` | track name text | |
| `name`, `addr` of `frame` | symbol name text | |
| `name` of `binary` | base name in the detail | |
| `path` attribute of `binary` | not read | opened, stored |
| source `path` text | base name in the detail, full text as in-memory discriminator | opened, stored, printed |
| `xpath` attribute of `node` | not read | evaluated, passed to a tool |
| ids and refs | lookups checked for existence and kind | trusted to be dense or ordered |
| DTD, custom entities | rejected | expanded |

No file is opened and no process is started because of anything the
document says.

### Messages

**XML-39.** The export command quoted in messages is exactly:

```
xcrun xctrace export --input FILE.trace --xpath '/trace-toc/run[@number="1"]/data/table[@schema="time-profile"]' --output profile.xml
```

It appears in the messages of XML-3 and XML-8 and in TRACE-2, TRACE-8
and TRACE-11.

**XML-40.** No message contains text from the document: no symbol
names, paths or attribute values. Positions are byte offsets.

## `.trace` bundle rules

**TRACE-1.** A path that is a directory is treated as a candidate
Instruments bundle (DETECT-5). Nothing inside the directory is read by
this tool.

**TRACE-2.** On a platform other than macOS the import fails at once,
without looking at the name and without starting a process. The message
tells the user to export the trace on a Mac with Xcode and contains the
command of XML-39.

**TRACE-3.** The path is made absolute and all symbolic links are
resolved. If that fails the message says the bundle cannot be opened
and carries the system's reason. Old wording:
`cannot open Instruments bundle (<reason>)`.

**TRACE-4.** The resolved path must be a directory whose extension is
`trace`, compared without regard to ASCII case. Otherwise the import
fails without starting a process. The message must contain
`.trace bundle`. Old wording: `expected an Instruments .trace bundle`.
A test pins that an ordinary directory is refused.

**TRACE-5.** The export runs this process, with each item a separate
argument and no shell:

```
/usr/bin/xcrun xctrace export --input <resolved path> --xpath /trace-toc/run/data/table[@schema="time-profile"]
```

There is no `--output`: the XML is read from the process's standard
output. Nothing is written to disk. The query selects the Time Profiler
table of every run, unlike the manual command of XML-39, which selects
run 1.

**TRACE-6.** Environment. If `DEVELOPER_DIR` is not set and the file
`/Applications/Xcode.app/Contents/Developer/usr/bin/xctrace` exists,
the process gets `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`.
This makes the export work when the active developer directory is the
Command Line Tools, which have no `xctrace`. A `DEVELOPER_DIR` set by
the user is left alone. The rest of the environment is inherited.

**TRACE-7.** Standard input is closed (null). Standard error is
discarded. Standard output is captured.

**TRACE-8.** If the process cannot be started, the message says `xcrun`
cannot be launched, carries the system's reason and contains the manual
command of XML-39.

**TRACE-9.** At most 268,435,456 bytes of output are accepted. More
fails with the size message of detection (DETECT-11). The output is not
checked for gzip.

**TRACE-10.** The whole export has 120 seconds: the output must be
complete and the process must have exited within that time, counted
from the start of reading. Otherwise the import fails. Old wording:
`Instruments export timed out after 120 seconds`.

**TRACE-11.** The process must exit successfully. On any other exit
status the output is discarded, even if it is complete, and the message
gives the status, tells the user to check Xcode, and contains the
manual command. Old wording:
`xctrace export failed (<status>), check Xcode and try <command>`.

**TRACE-12.** On every failure after the process started (size, timeout,
exit status, read error) the process is killed if still running and
reaped. No child process outlives the import.

**TRACE-13.** On success the captured bytes go straight to the XML
decoder. The result is the same as opening a file holding those bytes.
All XML rules and messages apply. In particular a bundle with more than
one run that has a Time Profiler table fails with the "multiple tables"
message of XML-8, and a bundle without Time Profiler data fails with
the "no table" message.

**TRACE-14.** Only the path the user gave is passed to `xctrace`. No
path, query or name taken from the exported XML is ever passed to a
tool or opened (XML-38).

## Rejections pinned by tests

Starting from one valid table holding the complete row of "Format
facts", each change below must fail:

| Change | Rule |
| --- | --- |
| `<frame ref="10"/>` to `<frame ref="11"/>` (a binary's id) | XML-18 |
| `<frame ref="10"/>` to `<frame ref="20"/>` | XML-18 |
| `<frame ref="10" id="14"/>` | XML-18 |
| `<frame ref="10" name="other"/>` | XML-18 |
| a second `process` inside the `thread` | XML-29 |
| `frame id="13"` to `frame id="10"` | XML-17 |
| a second `weight` in the row | XML-20 |
| weight `0` | XML-22 |
| sample-time `18446744073709551616` | XML-15 |
| `</node>` removed | XML-11 |
| `&amp;` in the source path replaced by `&unknown;` | XML-9 |
| `</trace-query-result>` removed | XML-12 |
| `<!DOCTYPE example>` in front | XML-9 |
| schema name `time-sample` | XML-8 |
| a second node with a `time-profile` schema | XML-8 |
| the document `<trace-toc/>` | XML-3 |
| 40 nested unknown elements inside the node | XML-10 |
| the `frame` reference repeated 1,024 times (1,026 frames) | XML-24 |

Changing `id="13"` to `id="4294967295"` must still import (XML-16).

## Weaknesses and open questions

1. **The stack element could not be checked against a real export.**
   The old code reads frames only as direct children of an element
   named `tagged-backtrace`. Exports from some Xcode versions name the
   stack column `backtrace`, and some may nest a `backtrace` inside
   `tagged-backtrace`. With the first, the first row fails with "needs
   a tagged-backtrace". With the second, XML-19 discards the frames and every
   sample silently becomes `[no stack]`. No real export is checked into
   the old repository. The new repository needs fixtures from each
   supported Xcode version before this decoder is written, as the
   charter's first quality gate asks.
2. **Unknown elements with `ref` break the import** (XML-19). A new
   column in a future Xcode works for the row that defines a value and
   fails at the first row that references it. The four ignored names
   are a hard-coded list. Treating every unrecognized element the same
   way, definition or reference, would be forward compatible.
3. **Multi-run bundles cannot be opened.** The automatic export asks
   for every run and the decoder then refuses more than one table. The
   advice points to run 1 only. The tool could list the runs and take a
   run number.
4. **Fixed caps on the export.** 120 seconds and 256 MiB are both easy
   to exceed with a recording of a few minutes, because the XML is
   verbose even with id/ref. There is no progress output during the
   wait, the export is repeated on every open, and nothing is cached.
5. **`xctrace` diagnostics are thrown away.** Standard error is
   discarded, so the user sees only an exit status. The first lines of
   it would usually explain the failure (wrong Xcode, damaged trace,
   unsupported version).
6. **Only the `time-profile` schema.** The CPU Profiler instrument
   (`cpu-profile`, weights in cycles) and raw `time-sample` tables are
   refused. The message says "no symbolicated Time Profiler table" for
   all of them and does not say which schemas were found.
7. **`thread-state` and `core` are ignored.** With "Record Waiting
   Threads" enabled, samples of blocked threads carry a weight and are
   counted like running ones. Nothing marks them.
8. **Thread identity rests on id/ref.** If an export repeated a thread
   definition instead of referencing it, each repetition would be a new
   track with the same name. The `tid` is read but only used as a name
   fallback, not as identity. Names come from `fmt`, a display string
   whose layout (`pid:` inside it) is not a stable interface.
9. **No process level.** A system-wide recording gives one flat list of
   threads in order of first appearance. The row-level `process` is not
   used.
10. **Binary identity is the base name.** Two different libraries with
    the same file name merge. `UUID` and `path` are ignored.
11. **Hiding source paths has a cost.** Two files with the same base
    name display identically, and the user cannot tell the symbols
    apart. The old tool reports such labels as ambiguous in
    comparisons. Whether to show a shortest distinguishing suffix is an
    open choice between privacy and clarity.
12. **The sentinel rule depends on position** (XML-25). A missing stack
    is accepted only when the sentinel is the last value in the row. A
    row whose missing stack column is not last would be rejected by
    XML-26. This looks accidental.
13. **One zero weight fails the whole file** (XML-22). Skipping such
    rows with a note would lose nothing.
14. **A row-level `process` reference is validated although unused**
    (XML-20), so a document can fail over a value the decoder does not
    need.
15. **Rows before the `schema` element** in the Time Profiler node are
    skipped silently (XML-6). Real exports put the schema first.
16. **Hard-coded tool locations.** `/usr/bin/xcrun` and
    `/Applications/Xcode.app`. An Xcode installed under another name
    (`Xcode-beta.app`) is only found through `xcode-select` or
    `DEVELOPER_DIR`.
17. **The extension check uses the resolved path** (TRACE-4). A
    symbolic link `run.trace` to a directory with another name is
    refused. A link with any name to a real `.trace` is accepted.
18. **Byte offsets in messages** (XML-11) count from the start of the
    payload after detection removed a BOM and leading whitespace, so
    they can be slightly off from the file.
19. **Limit messages do not say which limit.** All of XML-37 shares one
    sentence. Naming the limit and its value would let the user act.
20. **Unsymbolicated frames are named by address** and never match
    across runs. Binary plus offset would be stable. That needs the
    binary's load address, which the export is believed to carry in a
    `binary` attribute this decoder ignores. Check it on a fixture.
