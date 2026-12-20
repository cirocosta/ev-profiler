# Import: Instruments Time Profiler XML and `.trace` bundles

Two inputs, one decoder. A Time Profiler table exported by
`xctrace export` as XML is decoded directly. An Instruments `.trace`
bundle is first exported by running `xctrace`, and the output goes
through the same decoder.

Rule ids are stable. Tests cite them as `XML-n` and `BUNDLE-n`.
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
(BUNDLE rules) needs macOS.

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

It appears in the messages of XML-3 and XML-8 and in BUNDLE-2, BUNDLE-8
and BUNDLE-11.

**XML-40.** No message contains text from the document: no symbol
names, paths or attribute values. Positions are byte offsets.

## `.trace` bundle rules

**BUNDLE-1.** A path that is a directory is treated as a candidate
Instruments bundle (DETECT-5). Nothing inside the directory is read by
this tool.

**BUNDLE-2.** On a platform other than macOS the import fails at once,
without looking at the name and without starting a process. The message
tells the user to export the trace on a Mac with Xcode and contains the
command of XML-39.

**BUNDLE-3.** The path is made absolute and all symbolic links are
resolved. If that fails the message says the bundle cannot be opened
and carries the system's reason. Old wording:
`cannot open Instruments bundle (<reason>)`.

**BUNDLE-4.** The resolved path must be a directory whose extension is
`trace`, compared without regard to ASCII case. Otherwise the import
fails without starting a process. The message must contain
`.trace bundle`. Old wording: `expected an Instruments .trace bundle`.
A test pins that an ordinary directory is refused.

**BUNDLE-5.** The export runs this process, with each item a separate
argument and no shell:

```
/usr/bin/xcrun xctrace export --input <resolved path> --xpath /trace-toc/run/data/table[@schema="time-profile"]
```

There is no `--output`: the XML is read from the process's standard
output. Nothing is written to disk. The query selects the Time Profiler
table of every run, unlike the manual command of XML-39, which selects
run 1.

**BUNDLE-6.** Environment. If `DEVELOPER_DIR` is not set and the file
`/Applications/Xcode.app/Contents/Developer/usr/bin/xctrace` exists,
the process gets `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`.
This makes the export work when the active developer directory is the
Command Line Tools, which have no `xctrace`. A `DEVELOPER_DIR` set by
the user is left alone. The rest of the environment is inherited.

**BUNDLE-7.** Standard input is closed (null). Standard error is
discarded. Standard output is captured.

**BUNDLE-8.** If the process cannot be started, the message says `xcrun`
cannot be launched, carries the system's reason and contains the manual
command of XML-39.

**BUNDLE-9.** At most 268,435,456 bytes of output are accepted. More
fails with the size message of detection (DETECT-11). The output is not
checked for gzip.

**BUNDLE-10.** The whole export has 120 seconds: the output must be
complete and the process must have exited within that time, counted
from the start of reading. Otherwise the import fails. Old wording:
`Instruments export timed out after 120 seconds`.

**BUNDLE-11.** The process must exit successfully. On any other exit
status the output is discarded, even if it is complete, and the message
gives the status, tells the user to check Xcode, and contains the
manual command. Old wording:
`xctrace export failed (<status>), check Xcode and try <command>`.

**BUNDLE-12.** On every failure after the process started (size, timeout,
exit status, read error) the process is killed if still running and
reaped. No child process outlives the import.

**BUNDLE-13.** On success the captured bytes go straight to the XML
decoder. The result is the same as opening a file holding those bytes.
All XML rules and messages apply. In particular a bundle with more than
one run that has a Time Profiler table fails with the "multiple tables"
message of XML-8, and a bundle without Time Profiler data fails with
the "no table" message.

**BUNDLE-14.** Only the path the user gave is passed to `xctrace`. No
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
17. **The extension check uses the resolved path** (BUNDLE-4). A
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

## Changes in the rewrite

The new decoder follows the rules above except where a rule below says
otherwise. `model.md` wins over the "model contract" section and over
every mention of a symbol's detail. The bundle rules were renumbered
from `TRACE-n` to `BUNDLE-n`, with the same numbers, because the Chrome
trace spec owns `TRACE-n`.

**XML-41.** Replaces the byte offsets of XML-11 and XML-40. A position
is a line and a column in the text the decoder received, both counted
from 1. A column is a character, not a byte. Every message of this
decoder ends with ` at line L, column C`, except the messages that hold
the export command (XML-3, XML-8, XML-55). For an element the position
is where its start tag
begins. For an attribute it is where the value begins. For a bad
reference in text or in a value it is the `&`. For a truncated document
it is the end. A refusal by the model names the line of the element or
row it refused. A refusal when the profile is finished names no line.

**XML-42.** Replaces the detail of XML-31, and the `line` check of
XML-16. A symbol has the frame's name (XML-31, unchanged), the binary's
base name as its module, and the source file's base name as its file.
Its line is always 0. The `line` attribute of `source` is not read. It
is the line that was running, not the line where the function is
defined (`model.md`, SYM-3): a real export gives `main` the line of the
call it was in. So all samples of one function in one file are one
symbol. The hidden discriminator is unchanged: the full source path
(SYM-4).

**XML-43.** Replaces "demangling by the model" in the model contract.
The decoder demangles each frame name before it is interned (SYM-5).
Two mangled names that print the same are one symbol.

**XML-44.** Replaces XML-19, and the checks of XML-16 on elements that
are not recognized. Every element inside a row that XML-14, XML-46 and
XML-47 do not name is unknown. There is no list of ignored names:
`core`, `thread-state` and `device-session` are unknown like any future
column. An unknown element yields nothing. Its attributes and its text
are not read, so its `id` and `ref` may hold anything, repeat, collide
or name nothing. The limits on the number and the size of attributes
(XML-37) still apply to it. The elements inside it are read like
anywhere else: a recognized one is checked and registers its id, so a
later reference to it resolves. An unknown element is content, so one
inside a reference still fails XML-18.

**XML-45.** Replaces the last two bullets of XML-18 where a value is
not used, and "checked" in XML-20. A reference whose id is not
registered, or was registered by an element of another name, fails only
where its value is used:

| Reference | Used as a child of |
| --- | --- |
| `sample-time`, `weight`, `thread`, `tagged-backtrace`, `backtrace` | the row |
| `tid`, `process` | a `thread` |
| `pid` | a `process` |
| `binary`, `source` | a `frame` |
| `path` | a `source` |
| `frame` | a `tagged-backtrace` or a `backtrace` |
| `backtrace` | a `tagged-backtrace` |

Anywhere else it is ignored. Example: a row-level `<process ref="777"/>`
with no id 777 imports. The first two bullets of XML-18 still hold for
every recognized element. A definition is read, checked and registered
wherever it stands. A recognized element in a place that has no use for
it is otherwise ignored, except inside a `source` (XML-33).

**XML-46.** New. Changes `pid` in XML-14 from ignored to recognized.
Its text is a number (XML-15), it registers its id and it can be
referenced. A track says which thread it is (`model.md`, TRACK-4): the
thread id is the `tid` child of the `thread`, the process id is the
`pid` child of its `process`, and the process name is the `fmt` of that
`process`. When that `fmt` ends with ` (N)` and N is the process id,
the process name is the part before it: `demo (6)` with pid 6 is
`demo`. The track name of XML-28 is unchanged and uses the whole `fmt`.

**XML-47.** New. Answers the first open question for the layouts it
names. `backtrace` is recognized like `tagged-backtrace`: its `frame`
children are a call path, it registers its id, and only a `backtrace`
can refer to it. A `tagged-backtrace` holds frames, or one `backtrace`
whose call path it takes. A `tagged-backtrace` with frames and a
`backtrace`, or with two, is rejected. The stack of a row is its direct
child `tagged-backtrace` or `backtrace`. Two of them in any mix are a
repeated field (XML-20). A `backtrace` inside a `backtrace` is not
used.

**XML-48.** Replaces the second bullet of XML-25, and narrows XML-26.
A row without a stack element gets `[no stack]` when any direct child
of the row is a `sentinel`, wherever it stands. XML-26 rejects a row
only when it has neither. A `sentinel` never stands for a missing
`sample-time`, `weight` or `thread`.

**XML-49.** Replaces the single message of XML-37 and three rows of its
table. Each limit has its own message, which names the limit and its
value:

| Limit | Message starts with |
| --- | --- |
| Open elements, 32 | `more than 32 nested elements` |
| Attributes on one element inside a row, 32 | `more than 32 attributes on one element` |
| One attribute value inside a row, 65,536 bytes before unescaping | `an attribute value of more than 65536 bytes` |
| Text of one element that is read, 65,536 bytes before unescaping | `more than 65536 bytes of text in one element` |
| `process` `fmt`, 4,096 bytes | `a process label of more than 4096 bytes` |
| `binary` base name, 4,096 bytes | `a binary name of more than 4096 bytes` |
| Source base name, 4,096 bytes | `a source file name of more than 4096 bytes` |
| `process` definitions + `binary` definitions + distinct source paths, 500,000 | `more than 500000 processes, binaries and source files` |
| Bytes of `process` labels, `binary` base names and distinct source paths together, 64 MiB | `more than 67108864 bytes of process, binary and source file names` |
| Registered ids, 4,000,000 | `more than 4000000 ids` |

The text limit covers `path` and the four numbers, with all pieces of
the text added up. The 64 MiB budget used to cover source paths only.
The limit on pending values is gone: a row keeps one value per column,
and the frames of one backtrace are bounded by the model's depth limit
and fail with its message (XML-24). A repeated source path still costs
nothing. The two attribute limits apply to every element inside a row,
read or not.

**XML-50.** New. What XML-9 to XML-13 leave open about the XML itself.
A CDATA section is text and is not unescaped. Outside the root element
it is invalid. A character reference must name a character that XML 1.0
allows, so `&#0;` is an error like an unknown entity, and at most 16
bytes may stand between `&` and `;`. A `<` inside an attribute value is
invalid. An attribute must be set off by whitespace. One of `id`,
`ref`, `name`, `fmt` and `addr` given twice on a recognized element is
invalid. Every `<!` that does not open a comment or a CDATA section is
rejected as a document type declaration (XML-9). Element and attribute
names are not checked against the XML name grammar. Line breaks and
tabs inside an attribute value are kept as written.

**XML-51.** New. A `frame` with two `binary` children or two `source`
children is rejected. A `process` with two `pid` children is rejected.
This matches XML-29 for threads.

**XML-52.** New. A `path` whose text has no file name, because it is
empty or ends in `/` or `\`, gives its frame no file and no hidden
discriminator. The frame is the same symbol as one without a `source`.

**XML-53.** New. XML-17 does not say when an id is registered. It is
registered when its element closes. An element therefore cannot refer
to itself or to an element around it, and an id shared by an element
and one inside it is reported at the outer element.

**XML-54.** New. A document without any element fails with the message
of XML-3. The `name` of a `schema` is compared as written, without
unescaping (XML-6).

**XML-55.** Replaces the silent skip of XML-6 for rows that no `schema`
precedes. A `row` in a node that has had no `schema` yet is rejected.
The message says the table has no schema, tells the user to export one
table of one run, and contains the command of XML-39. The reason is in
the real export: `xctrace` writes the `schema` only in the first node
of a document. A second run's Time Profiler table is such a node, and
it cannot be told from any other table. Under XML-6 its samples were
dropped without a word. A node without rows needs no schema. A node
whose schema is not `time-profile` is still skipped (XML-7). BUNDLE-13
expects the "multiple tables" message for a bundle with several runs.
With this `xctrace` it gets this message instead.

### Checked against a real export

`xctrace` 27.3 (Xcode 27.3, 27C47) on macOS 27.2.1, Time Profiler
template, three recordings of one launched process each. The exports
match "Format facts":

- `tagged-backtrace` holds its `frame` elements directly. It has an
  `id` and no `fmt`. The layouts with `backtrace` (XML-47) were not
  seen.
- A missing stack is a `<sentinel/>` as the last child of the row.
- `source` has a `line` attribute and no `id`. Its `path` child has the
  `id` or the `ref`.
- `core` and `thread-state` are referenced with `ref` from the second
  row on. Under XML-19 as written, only the hard-coded list let such a
  file import.
- `process` holds `pid` and `device-session`. Its `fmt` is `NAME (PID)`.
  The `fmt` of `thread` is `NAME (0xTID) (PROCESS, pid: PID)`.
- `binary` has `name`, `UUID`, `arch`, `load-addr` and `path`. This
  answers weakness 20: the load address is there.
- An unsymbolicated frame has a `name` that is itself an address. It
  differs from `addr` and repeats across frames, so it looks like the
  start of the function.
- The `schema` holds `col` elements with `name` children. The `xpath`
  attribute of `node` is in single quotes. The only entities are
  `&lt;`, `&gt;` and `&amp;`.

Exports of several tables, and of a bundle with two runs through the
query of BUNDLE-5, differ from "Format facts":

- Only the first `node` has a `schema`. Every later node starts with
  its rows (XML-55).
- Ids run on across nodes, and a later node refers to values that an
  earlier node defined. So XML-7, which registers nothing from a
  skipped node, cannot read a Time Profiler table that is not first.
- In the second run's table the main thread's rows refer to the
  `thread` and the `process` that the first run defined, with the first
  run's pid. A second thread got a definition of its own. The two runs
  cannot be read from one document.

No real export is checked in yet. The charter's first quality gate
still needs fixtures from each supported Xcode version.

### Weaknesses after the rewrite

Closed: 2 (XML-44), 12 (XML-48), 14 (XML-45), 15 (XML-55), 19
(XML-49). Closed in
part: 1 (XML-47 reads the three layouts, but only one was seen in a
real export) and 18 (XML-41 gives lines and columns, but they still
count from the payload after detection removed leading whitespace, so
the line is off by the blank lines in front). All others stay open,
including the bundle ones.

New:

21. **The id limit is reached before the record limit.** Every row
    with a new sample time registers it. The real exports register
    between 0.9 and 1.6 ids per row. An export of about 2.5 million
    samples can fail with the id message of XML-49, although the model
    takes 4,000,000 records.
22. **Ids are kept for the whole table.** The table is the decoder's
    main memory cost: 16 bytes per id, and up to twice that while it
    grows. Most ids, the sample times, are never referenced.
23. **One document cannot hold two runs.** See the facts above. This
    narrows weakness 3: the bundle import has to export each run on its
    own, with the run number in the query, and the query of BUNDLE-5
    has to change.

### The bundle rules in the rewrite

`ev-profile-record` runs the export (`xctrace::time_profile`) and
`ev-profiler` hands the result to the decoder. BUNDLE-1 to BUNDLE-4,
BUNDLE-7 (but see BUNDLE-17), BUNDLE-9, BUNDLE-10, BUNDLE-12 and
BUNDLE-14 hold as written. Checked on real bundles of one run with
xctrace 27.3; the rules for several runs are checked against a real
export of two runs and a stand-in for the tool.

- **BUNDLE-15** Replaces the query of BUNDLE-5 and the last sentence of
  BUNDLE-13 (weaknesses 3 and 23). A bundle is read one run at a time.
  - With a run number `N` (`--run N`) the query is
    `/trace-toc/run[@number="N"]/data/table[@schema="time-profile"]`.
  - Without one the query is the one of BUNDLE-5, for every run. The
    export names the run of each table in the `xpath` of its `node`
    (`//trace-toc[1]/run[2]/...`). When it holds tables of more than
    one run, the import fails and lists them:
    `the bundle holds 2 runs (1, 2): choose one with --run` (BUNDLE-20).
    A bundle of one run costs one export, and the table of contents is
    never asked for: each call of the tool takes about two seconds.
  - A run number for a path that is not a bundle is an error.
- **BUNDLE-16** Replaces BUNDLE-6 (`record.md`, weakness 16). The export
  runs first with the environment as it is, so the Xcode that
  `xcode-select` or `DEVELOPER_DIR` names is the one used. Only when
  that run fails, `DEVELOPER_DIR` is not set and
  `/Applications/Xcode.app/Contents/Developer/usr/bin/xctrace` is a
  file, the export runs once more with `DEVELOPER_DIR` set to that
  Xcode. With the Command Line Tools active the first run fails in a
  few milliseconds.
- **BUNDLE-17** Replaces the messages of BUNDLE-2, BUNDLE-8 and
  BUNDLE-11 and the "discarded" of BUNDLE-7. Standard error is read, at
  most 64 KiB of it, and the last line of it that is not blank is the
  reason given for a failure:
  `xctrace export failed (exit status: 10): Export failed: ...`.

  | Case | Message |
  | --- | --- |
  | not macOS | `an Instruments .trace bundle is read with Xcode, on macOS. Export it there: <command of XML-39>` |
  | the path cannot be resolved | `cannot open the bundle (<reason>)` |
  | a directory that is no bundle | `a directory is read only when it is an Instruments .trace bundle` |
  | `xctrace` is not found (BUNDLE-19) | `xctrace was not found: xcrun --find xctrace <what went wrong>. Export by hand: <command>` |
  | `xctrace` cannot be started | `xctrace cannot be started (<reason>). Export by hand: <command>` |
  | more output than the bound | `xctrace export printed more than 268435456 bytes` |
  | too slow | `xctrace export did not finish within 120 seconds` |
  | the tool fails | `xctrace export failed (<status>): <its last line>` |

  The time and size bounds are values of the library call, so a caller
  can raise them (weakness 17). The command line uses the defaults. A
  time bound that is not whole seconds is told in milliseconds
  (`within 200 ms`).
- **BUNDLE-19** Replaces the process of BUNDLE-5 and all of BUNDLE-16.
  `xcrun` does not become the tool it finds: it starts it and waits. A
  call that stops `xcrun` at a bound would leave `xctrace` running,
  against BUNDLE-12, and a process group cannot be signalled without
  `unsafe` code. So the tool is found once and then run itself:
  - `/usr/bin/xcrun --find xctrace` runs with the environment as it is,
    with 10 seconds and 4096 bytes. The path it prints is the tool.
  - When that fails, `DEVELOPER_DIR` is not set and
    `/Applications/Xcode.app/Contents/Developer/usr/bin/xctrace` is a
    file, that file is the tool, and it runs with `DEVELOPER_DIR` set
    to that Xcode. With the Command Line Tools active this is the
    usual case.
  - Otherwise the import fails with the failure of `xcrun` as the
    reason.
  - Each export is then `<tool> export --input PATH --xpath QUERY`. A
    failed export is not tried again.
  Checked on this machine: `xcrun xctrace` has one child process, the
  tool, and the tool run directly has none.

Still open: no bundle is checked in as a fixture (a bundle is a
directory of binary files that only Xcode reads, and a test run has no
Xcode), tables other than the time profile, and a run chosen by
anything but its number.

## Signposts

Read from the `os-signpost` tables that `xctrace export` writes. They
are how an application says when its own work began and ended: a frame,
a phase of a frame, a request. Instruments stamps them with the clock
of the time profile, and with the thread and the process, so spans and
samples line up with nothing to guess.

Facts, from a Time Profiler recording made with xctrace 27.3 on macOS
27.2 (`tests/fixtures/instruments/frames.xml.gz`):

- The template records the tables of category `PointsOfInterest`
  without being asked. Another category needs the `os_signpost`
  instrument (`xctrace record --instrument os_signpost`).
- A row holds, as direct children: `event-time` (nanoseconds on the
  clock of `sample-time`), `thread` and `process` as in a time profile,
  `event-type` (`Begin`, `End` or `Event`), a scope,
  `os-signpost-identifier`, `signpost-name`, the format string, a
  backtrace or a sentinel, `subsystem`, `category`, `os-log-metadata`
  whose `fmt` is the formatted message (a sentinel when there is none),
  and the place it was emitted from.
- The toc lists the `PointsOfInterest` table twice. An export of both
  writes the second as rows that refer to the first: every signpost is
  there twice.
- Only the first table of an export has a `schema`, whatever the
  tables hold (XML-55). An export of signposts and a time profile
  together leaves the time profile without one. So the two are
  exported apart.
- The clock of the trace is the uptime clock of the machine less a
  constant: a signpost emitted right after reading
  `clock_gettime_nsec_np(CLOCK_UPTIME_RAW)` was stamped 58 041 ns after
  the event before it, and the application measured 57 791 ns.

Rules:

- **XML-56** Replaces "exactly one" in XML-3. A file may hold several
  exports of one run, one after another, each with its own XML
  declaration and its own `trace-query-result`. Ids belong to the
  export that defines them: a `ref` never reaches into another export.
  XML-8 counts time-profile tables over the whole file. `cat` of two
  exports is such a file, and it is what the bundle import builds
  (BUNDLE-18).
- **SIGNPOST-1** A table whose schema is `os-signpost` holds signposts.
  In an export whose first schema is `os-signpost`, every later table
  without a schema holds signposts too. XML-55 stays for every other
  export. A file needs a time-profile table or a signpost table with a
  row; with signposts alone it is a recording of spans.
- **SIGNPOST-2** A thread is the same thread in two exports when its
  track name, `pid`, `tid` and process name are equal. The tracks of
  its signposts state the same `pid`, `tid` and process as the track of
  its samples.
- **SIGNPOST-3** A row must hold an `event-time`, a `thread`, an
  `event-type` and a `signpost-name`, each once; otherwise the import
  fails with
  `a signpost without an event-time, a thread, an event-type or a name`.
  An `event-type` other than `Begin`, `End` and `Event` fails. A
  missing identifier is 0. `event-time`, `event-type`,
  `os-signpost-identifier`, `signpost-name` and `os-log-metadata` take
  `id` and `ref` like every element (XML-17, XML-18). Nothing else of
  the row is read.
- **SIGNPOST-4** A `Begin` and an `End` are one interval when process,
  identifier and name are equal. An end closes the last begin that
  waits on its own thread, and when none does, the last that waits on
  any thread: two threads that use one identifier and one name keep
  their own intervals, and an interval may still end on another thread
  than it began on. The interval belongs to the thread of its begin.
- **SIGNPOST-5** Signposts are taken in order of time. The export does
  not keep the order of the signposts of one instant (a real export
  has `Begin paint` before `End hash` at one tick, and the reverse), so
  within an instant every end is taken before every begin: an end
  closes what began earlier, and an interval that begins at the tick
  where another of its key ended touches it and is a second interval.
  An end that no earlier begin waits for is then paired with a begin of
  its own instant: an interval of no length (SIGNPOST-9). The intervals
  of a thread are placed in order of start, the longer first of two
  that start together, and of two with one range the one that began
  first in the file. An interval goes onto the first of the thread's
  signpost tracks where nothing is open, or where the innermost open
  interval ends no earlier than it does. On a track, intervals
  therefore nest, and each is one span of the model (SPAN-1), whose
  samples the model derives (SPAN-4): each stretch of the clock is one
  `intervals` sample whose path is the open intervals from the
  outermost to the innermost. An interval that crosses another on its
  thread is on a later track, whole.
- **SIGNPOST-6** Signposts that are equal in time, thread, type,
  identifier, name and message count once.
- **SIGNPOST-7** Track names are `signposts · THREAD` for the first
  track of a thread and `signposts N · THREAD` from the second on,
  where THREAD is the name of XML-28. The symbol of an interval is the
  signpost's name, or `[no name]` when it is blank. A name is at most
  4096 bytes.
- **SIGNPOST-8** The message of a signpost is the `fmt` of its
  `os-log-metadata`, trimmed, at most 4096 bytes. The message of a
  `Begin` is the label of its span (model, SPAN-6, OCCUR-4). The
  message of an `End` is not used. An `Event` is a mark on the first
  signpost track of its thread, labelled `NAME` or `NAME: MESSAGE`. A
  thread with events and no intervals has that track for its marks.
  Names and messages are not symbols until something shows them: the
  name of an interval and the label of an event are, and nothing else.
  All of them together are at most the bytes of names that the model
  allows (LIMIT-1).
- **SIGNPOST-9** Left out and counted: a begin that never ends, an end
  that nothing began, and an interval of no length.
- **SIGNPOST-10** Notes, each only when its count is not 0. The note of
  XML-36 appears only when there is a time-profile table.
  - `Signposts appear as spans on the tracks named signposts (N intervals).`
  - `Signposts that have a begin without an end, or an end without a begin are left out (N).`
  - `Signposts that begin and end at the same instant are left out (N).`
  - `Signpost intervals that cross another on their thread are on a track of their own (N).`
  - `Signpost intervals that cross one another more than 8 deep are left out (N).`
- **SIGNPOST-11** Limits: 4 000 000 signposts in a file, and 8 signpost
  tracks for a thread. The limits of the model and of XML-37 apply.
- **SIGNPOST-12** When there are signposts and samples, the preferred
  track (TRACK-10) is the `points` track with the most samples, the
  first of equals. Spans are many and would otherwise be what a
  question is asked of.
- **BUNDLE-18** The bundle import exports twice, at the same time: the
  query of BUNDLE-15, and the same query with `os-signpost` in the
  place of `time-profile`. The result is the first document, a line
  feed and the second (XML-56). The two halves are bounded apart
  (BUNDLE-9), and the decoder gets them without a bound of its own.
  What became of the signposts is one of:
  - read: they follow the time profile;
  - absent: the tool failed and its last line holds
    `did not match anything`, which is what it says of a run that has no
    such table. The time profile stands alone;
  - too large or too slow: the import fails (BUNDLE-9, BUNDLE-10),
    because the bounds are the caller's to raise;
  - failed for any other reason: the time profile stands alone, and the
    caller is given the failure. The command line prints it as a
    warning (`cli.md`, CMD-13), because a question about spans would
    otherwise find none without a word.
- **BUNDLE-20** A run may have signposts and no time profile: a
  recording with the `os_signpost` instrument alone. The two tables are
  told apart alike. A time profile that the tool refuses with
  `did not match anything` is absent, and when the signposts were read
  they are the recording: its spans (SIGNPOST-1). When neither table
  was read the import fails, with what the signposts failed with when
  that is something else than their absence, and else with the refusal
  of the time profile. The runs of BUNDLE-15 are those of either table:
  signposts of a second run are not read on the clock of the first.

### What an application emits

Nothing here is specific to a toolkit. For a frame and its phases:

```c
os_log_t log = os_log_create("dev.example.app", OS_LOG_CATEGORY_POINTS_OF_INTEREST);
os_signpost_id_t id = os_signpost_id_make_with_pointer(log, frame);
os_signpost_interval_begin(log, id, "frame", "serial=%llu", serial);
os_signpost_interval_begin(log, id, "paint");
/* ... */
os_signpost_interval_end(log, id, "paint");
os_signpost_interval_end(log, id, "frame");
```

- one name per phase, the same in every frame, so that the occurrences
  of a phase add up (`--during paint`);
- what tells one occurrence from another goes in the message of the
  begin, not in the name (`--labelled serial=412`);
- begin and end on the thread that does the work, because that is the
  thread whose samples are chosen (PICK-11);
- the category `PointsOfInterest`, or the recording needs the
  `os_signpost` instrument.

When the spans are in a file of the application's own, an `Event`
signpost is the anchor that lines the two up (`cli.md`, PICK-13): the
application reads the clock of its file and emits the signpost in the
same breath, and the pair is the reading and the signpost's
`event-time`. In the fixture: `--anchor 94977036182750ns=702864000ns`.

Still open: signposts on Linux (`perf` has no equal; the frame recording
of milestone 3 carries its own clock anchors), the backtrace of a
signpost, an anchor that is read from the two files and not stated, and
choosing occurrences by a range of serials.

