# Input formats

`ev-profiler` reads nine formats into one model: tracks that hold
samples, spans and marks ([model.md](model.md)). This page says what
is taken from each format and what is left behind. The commands that
query a recording are in [cli.md](cli.md).

| Name | Written by | How to get a file | What it gives |
| --- | --- | --- | --- |
| `pprof` | Go `runtime/pprof`, `go tool pprof` | `go test -bench . -cpuprofile cpu.pprof` | one aggregate track per sample type |
| `folded` | stack collapsing scripts, `ev-profiler folded` | one line per stack: `main;work 3` | one aggregate track |
| `sample` | macOS `sample` | `sample PID 1 -file out.txt` | one aggregate track per thread |
| `perf-script` | Linux `perf` | `perf record -g`, then `perf script --ns -i perf.data -F comm,pid,tid,time,event,ip,sym,dso > perf.txt` | timed samples per thread and event |
| `chrome-trace` | Chrome, Node, any writer of trace events | `node --trace-event-categories v8 app.js` | spans and marks per thread, embedded CPU profiles |
| `cpuprofile` | V8 | `node --cpu-prof app.js` | timed samples, one track |
| `firefox` | Firefox Profiler, Samply | save the profile from Firefox Profiler | samples and marks per thread |
| `speedscope` | speedscope and its exporters | export from speedscope | one track per profile: samples or spans |
| `instruments` | Xcode Instruments | `xctrace record --template 'Time Profiler' --output run.trace --launch -- ./app` | timed samples per thread, signposts as spans and marks |

`ev-profiler formats` prints the names.

## Opening a file

A FILE is a path, `-` for standard input, a directory that
[`record`](cli.md#recording-a-program) made, or an Instruments `.trace`
directory ([Instruments bundles](#instruments-bundles)). Anything that
is not a directory is read, a FIFO included.

Content that starts with `1F 8B` is gzip and is decompressed, whatever
the name. Members that follow one another are joined. One layer is
removed: a gzip of a gzip is named and refused, and so are zstd and
xz. A UTF-8 byte order mark is removed, and every
format but pprof must be UTF-8. At most 268,435,456 bytes (256 MiB)
are read: of the file, of standard input, of what gzip expands to.
After a member of a gzip file, line feeds, spaces and zero bytes are
passed over, as `gzip` does. Anything else there is a damaged file.

The format is detected. The first rule that fits decides:

1. The name ends in `.pprof`, `.prof` or `.pb`: pprof. Case is
   ignored and one trailing `.gz` is set aside. Standard input has no
   name.
2. The content has a byte below `0x09` and parses as a pprof message
   with sample types and strings: pprof, whatever the name. This is
   how a profile from a pipe is found.
3. Leading whitespace is skipped by the rules below. Content that
   starts with `PERFILE2`, `2ELIFREP` or `PERFFILE` is a raw perf
   capture: refused.
4. Nothing is left: `the recording is empty`.
5. The name ends in `.folded` or `.collapsed`: folded. In `.perf` or
   `.perf-script`: perf-script.
6. The content is not UTF-8: refused.
7. The first character is `<`, `[` or `{` and the first line is a
   line of folded stacks (frames with `;` between them, whitespace, a
   weight in digits): folded. A kernel stack starts with `[kernel]`.
8. The first character is `<`: instruments. It is `{` or `[`: JSON,
   chosen by the table below.
9. The text starts with `Analysis of sampling ` or has a line that is
   `Call graph:`: sample. Else the first line that is not blank and
   does not start with `#` decides: a perf sample header is
   perf-script, a line with a `;` is folded.
10. Otherwise the format is not recognized.

A JSON document is checked for syntax to its end, then chosen by its
top level. A member that is `null` counts as absent.

| Top level | Format |
| --- | --- |
| an array, or an object with `traceEvents` | `chrome-trace` |
| `nodes`, without `snapshot` | `cpuprofile` |
| `meta` and `threads` | `firefox` |
| `profiles`, `$schema`, or `shared` without `meta` | `speedscope` |
| `snapshot` | refused: a V8 heap snapshot |
| `head` | refused: a legacy CPU profile or a sampling heap profile |

`--format NAME` skips detection, and an empty file is then answered by
the decoder: `folded: no samples, intervals or marks that can be
used`. A `.trace` directory has one format: with it `--format` takes
`instruments` and nothing else.

Detected or named, the decoder reads the content after gzip and the
byte order mark, with the whitespace it starts with: a line or a
column in a message is the one an editor shows.

One edge of detection: a folded file whose first stack has one frame
(`main 5`) is not recognized. One word and a number say too little. A
`.folded` name or `--format folded` reads it.

## Limits

A recording that exceeds a limit is refused, with the message shown.

| What | Limit | Message |
| --- | --- | --- |
| input bytes; bytes after gzip | 268,435,456 | `the recording is larger than 268435456 bytes`, `the recording expands to more than 268435456 bytes` |
| samples and marks, all tracks | 4,000,000 | `the recording exceeds 4000000 samples and marks` |
| spans, all tracks | 2,000,000 | `the recording exceeds 2000000 spans` |
| functions | 500,000 | `the recording exceeds 500000 symbols` |
| call paths | 2,000,000 | `the recording exceeds 2000000 call paths` |
| frames in one call path | 1,024 | `the recording exceeds 1024 frames in one call path` |
| tracks | 8,192 | `the recording exceeds 8192 tracks` |
| bytes of one function (name, module, file), track name or label | 65,536 | `the recording exceeds 65536 bytes in one name` |
| bytes of all names | 67,108,864 | `the recording exceeds 67108864 bytes of names` |
| JSON nesting | 128 levels | a positional error at the bracket that opens level 129 |
| pprof: mappings, locations, functions; lines of all locations, strings | 2,000,000 each; 4,000,000 each | `more than 2000000 pprof locations` |
| chrome-trace: events kept | 4,000,000 | `more than 4000000 trace events to keep` |
| chrome-trace: threads and CPU profiles; named threads and processes | 16,384 each | `more than 16384 threads and CPU profiles` |
| chrome-trace: a thread or process name; an event `id` | 4,096 bytes; 256 bytes | `a thread or process name is longer than 4096 bytes`; the event is skipped |
| cpuprofile: nodes; links between nodes; samples | 2,000,000; 2,000,000; 4,000,000 | `more than 2000000 CPU profile nodes` |
| firefox: sample and marker rows; strings; stack and frame rows | 4,000,000; 2,000,000; 2,000,000 | `more than 4000000 Firefox samples or markers` |
| firefox: functions, resources and sources, libraries; text of the names it puts together | 500,000 each; 256 MiB | `more than 500000 Firefox functions`, `Firefox labels expand to more than 256 MiB of text` |
| speedscope: frames; samples and events; a frame's `file` | 500,000; 4,000,000; 65,536 bytes | `too many speedscope frames`, `too many speedscope samples or events`, `speedscope source path exceeds 64 KiB` |
| instruments: nested elements, attributes on one element; an attribute value, the text of one element | 32 each; 65,536 bytes each | `more than 32 nested elements`, `an attribute value of more than 65536 bytes` |
| instruments: ids in one export; signposts | 4,000,000 each | `more than 4000000 ids` |
| instruments: processes, binaries and source files | 500,000, and 67,108,864 bytes of names | `more than 500000 processes, binaries and source files` |
| instruments: a process label, binary, source file or signpost name, signpost message | 4,096 bytes | `a signpost name of more than 4096 bytes` |
| perf-script, sample: call chain depth | 1,024 | `the call chain is deeper than 1024 on line N`, `invalid stack depth on line N` |
| perf-script: command, id and event of a sample; sample: a row after ` (in ` | 131,072 bytes | the line is not a sample; `oversized image details on line N` |
| `.trace` bundle: each export | 120 seconds, 268,435,456 bytes | `xctrace export did not finish within 120 seconds` |

A recording carries at most 32 notes. A note longer than 4,096 bytes
and every note past the 32nd are dropped.

## Names

A function is its name, module, source file and line together. Two
frames are the same function only when all four are equal. Each format
section says which of the four it fills.

Rust names are demangled, both the legacy form (`_ZN...E`, the hash
removed) and v0 (`_R...`): `_ZN4core3fmt5write17h0123456789abcdefE`
is shown as `core::fmt::write`. Nothing else is: the C++ name
`_ZN3foo3barEv` stays as it is, and so do Swift and Go names. Where a
format gives the path of a binary, the module is its last component.
A frame without a name is shown by its address (`0x7ff0`).

## pprof

- **Tracks.** One aggregate track per sample type, in file order,
  named by the type (`cpu`, `alloc_space`). The unit comes from the
  type's unit: `nanoseconds` to `seconds` (and `ns`, `us`, `ms`, `s`)
  give time; `bytes`, `kilobytes`, `megabytes` (and `b`, `kb`, `mb`)
  give bytes; `count` on a type named `samples` gives samples;
  everything else is a count. No clock, spans, marks or ids. The
  default is the type that `default_sample_type` names, else the last.
- **Weight.** The sample's value for that type. A zero adds nothing. A
  negative value is skipped and counted in a note.
- **Names.** Function name, else `system_name`, else the address.
  Module from the mapping's file name. File and `start_line` of the
  function: where the function starts, not the line that was sampled.
  Inlined lines become frames. A sample without locations is
  `[no stack]`. A note counts distinct locations that use an address
  for a missing name in at least one frame. Only locations in samples
  with positive weight count, once across all tracks.
- **Addresses.** A nonzero address in the mapping's half-open range
  `[memory_start, memory_limit)` becomes `+0x197be1 (build abc123)`
  when the mapping records a build ID of 1 to 96 visible ASCII bytes.
  The offset is `address - memory_start + file_offset`. On overflow, an
  invalid or missing ID, or an unusable range, the name stays absolute.
  The reader uses the recorded ID verbatim without opening the binary.
- **Not read.** Labels (a note counts the samples that carry them),
  `time_nanos`, comments. `duration_nanos` and the period appear only
  in notes.
- **Refused.** A profile without sample types, an id that is not
  defined or is defined twice, a sample whose values do not match the
  types.

```
$ ev-profiler summary cpu.pprof
cpu.pprof: pprof, 2 tracks, 47 functions

     #  kind       unit     samples  weight  name
     1  aggregate  samples      108     175  samples
  >  2  aggregate  time         108  1.75 s  cpu
...
Note: Sampled every 10000000 nanoseconds of cpu.
Note: The profile covers 2.028 s.
```

## folded

- **Tracks.** One aggregate track, `All stacks`, unit count. No clock,
  spans, marks or ids. A frame has a name only.
- **Weight.** Each line is `frame;frame;... WEIGHT`, root first. The
  weight is the text after the last whitespace: decimal digits, above
  zero. A frame may hold spaces. Each line is one sample. Blank lines
  and lines that start with `#` are skipped.
- **Refused.** A line without a weight, a weight of 0 or with a
  fraction (`line 2 needs a stack and a positive integer weight`), an
  empty frame (`empty frame on line 2`).

## sample

- **Tracks.** One aggregate track per thread row of the `Call graph:`
  section, named as the row is written (`Thread_2794513`), unit
  samples. The thread id is recorded, the process id is not. No clock,
  spans or marks.
- **Weight.** The report is a tree of inclusive counts. Each row gives
  one sample whose weight is its count less the counts of its
  children; a row with nothing left gives none. What a thread row has
  left is `[no stack]`.
- **Names.** `main  (in demo) + 52  [0x100003f24]  demo.c:12` gives
  name `main`, module `demo`, file `demo.c`. The offset, the address
  and the line are dropped. A bracketed address used in place of
  `???` is marked as absolute in function comparisons.
- **Not read.** Everything outside the call graph: the header, the
  totals after it, the binary images.
- **Refused.** No `Call graph:` line (`the call graph is missing`), an
  empty graph, children that add up to more than their parent, a row
  without a count, indentation that is odd or skips a level.
- **Surprises.** Waiting threads are sampled too, and a note says so.
  The default track is the thread with the most distinct stacks, which
  need not be the main thread.

## perf-script

- **Tracks.** One per command, id and event: `ls 1234  cpu-clock`.
  Kind points, unit samples. The idle task (tid 0) gets a track per
  CPU when the export includes it, as in `swapper 0 [CPU 1]  cpu-clock`.
  The export includes the tid and, for `PID/TID`, the pid.
  Some per-process
  recordings lack CPU IDs. Requesting `cpu` from `perf script` then
  fails. To distinguish idle threads, record with `--sample-cpu` and
  add `cpu` after `tid` in the export field list.
- **Weight.** 1 for each sample. A period, when printed, is ignored
  and a note says so.
- **Clock.** The sample's timestamp: seconds, one to nine decimals.
- **Names.** The symbol without `+0xOFFSET`. For `[unknown]`, `??` and
  `???` the name is the PC, marked as absolute in function comparisons.
  The module is the image name with any trailing ` (deleted)` removed.
  The image `[unknown]` is no module. A frame marked `(inlined)` takes
  the module of its caller.
- **Fields.** A sample needs `comm`, `tid`, `time`, `event` and, for
  each frame, `ip`, `sym` and `dso`. `pid`, `cpu` and `period` are
  optional. Blank lines and `#` lines are skipped.
- **Source lines.** To locate costs inside a function, export with
  `perf script -F +srcline`. Perf prints an indented `file:line` after
  the frame. The leaf identifies a sampled instruction and callers
  identify call sites, so a function has a row for each of its lines
  that was observed in function listings and call trees, rather than a
  single row with its whole cost.
  This is the one reader where the line is not where the function
  starts: perf prints source lines only when the export asks for them.
  Use `top --by file` to combine rows by file, or `top --by line` to
  combine rows by observed file and line. With source lines perf
  writes an inlined frame without an image and `(inlined)` after its
  source line. `--no-inline` in the export keeps inlined code in the
  function that it was inlined into. Perf can print only
  basenames, so unrelated files such as `mod.rs` can share a row.
  Add `--full-source-path` to the export command to keep paths when
  available. Check for private paths before sharing a recording.
  Omit `srcline` for function totals. A zero line number means the
  line is unknown. Both `??:0` and a name followed by a hexadecimal
  address in brackets (`[kernel][ffffffff81234567]`, what perf prints
  without debug information) give no source location.
- **Refused.** Any other line fails the whole file, with its line
  number and the export command: tracepoint output, a sample without
  frames, a frame without symbol and image.

## chrome-trace

- **Tracks.** One per thread that has spans or marks, in order of pid
  and tid: `main 1 · app 7`, kind intervals, unit time. Names come
  from the `M` events `thread_name` and `process_name`; without them
  the track is `Thread 0 · Process 0`. A missing pid or tid is 0.
  An id is an integer, also when it is written in quotes or as a
  float: `"7"`, `7.0` and `7e0` are 7. An event with any other id,
  such as `"main"` or `7.5`, is skipped and counted in a note.
- **Spans.** `X` events, and `B`/`E` pairs. An `E` closes the last
  open `B` of its thread, whatever name it carries. A span's function
  is the event's `name`, with `cat` as its module. The samples of the
  track are derived: each stretch of time is billed to the spans open
  over it. A span that crosses another on its thread moves to a track
  `<thread> · overlap N`, and a note counts them.
- **Marks and clock.** `i`, `I` and `R` events, and spans of no
  length, are marks. `ts` and `dur` are microseconds.
- **CPU profiles.** `Profile` and `ProfileChunk` events form a track
  `<thread> · CPU <id>`, and an event named `CpuProfile` a track
  `<thread> · CPU`: kind points, unit samples, read like a
  [cpuprofile](#cpuprofile). The first starts at the `ts` of its
  `Profile` event, the second at its own `startTime`, else its `ts`.
- **Skipped, counted in notes.** Events that are not objects, that
  lack a `ts` or `dur`, with a negative time, of another phase
  (counters, flows, async), `B` or `E` without a partner, CPU profiles
  that are empty or broken. A trace where nothing is left is refused:
  `nothing in the trace can be used.`, followed by the notes.
- **Surprises.** An array may end after any event without its `]` (a
  note says the trace may be cut short); an object with `traceEvents`
  must be complete. The default track is the one with the most
  samples, which can be an embedded CPU profile.

## cpuprofile

- **Tracks.** One, `JavaScript`. No spans, marks or ids.
- **Weight and clock.** With `samples` and `timeDeltas`: kind points,
  one sample of weight 1 at `startTime` plus the deltas so far
  (microseconds). With `samples` alone: aggregate, one count per
  sample. With neither: aggregate, each node's `hitCount`.
- **Names.** `functionName`, or `(anonymous)`. File is the `url`, or
  `script <scriptId>`. Line is `lineNumber` plus one. No module.
- **Notes.** Samples in `(idle)` count like any other; a note says how
  many. Samples outside `startTime..endTime` are kept, with a note.
- **Refused.** A sample or link to a node that does not exist,
  `timeDeltas` of another length than `samples`, a cycle, a node with
  two parents, more than one root, no samples and no hit counts.

## firefox

- **Tracks.** One per thread, in file order: `app / worker [42:43]`
  is thread `worker` of process `app`, pid 42, tid 43.
  `samples.weightType` decides the rest: `samples` or none gives
  points and samples, `bytes` gives points and bytes, `tracing-ms`
  gives intervals and time. The pid and tid are recorded when they are
  whole numbers or strings of digits. The default is the first thread
  of `meta.initialSelectedThreads`.
- **Weight.** The `weight` column, 1 without it. Rows without a stack
  or with weight 0 are dropped and counted in notes.
- **Clock.** `time` or `timeDeltas`, milliseconds. When a time is
  below zero the clock is moved to start at 0; a note gives the offset.
- **Marks.** Markers. An instant marker is a mark with its name. An
  interval marker is two marks, `<name> (start)` and `<name> (end)`.
  Markers never become spans.
- **Names.** Function name, or `(unnamed)`. Module is the library, else
  the resource. File and line of the function.
- **Not read.** Counters, allocation tables (a note says so), marker
  payloads.
- **Refused.** A raw Gecko profile ([Errors](#errors)), a time unit
  other than `ms`, a negative weight (`Comparison profiles are not
  supported`), an unknown `weightType`.
- **Surprises.** Samples in the `Idle` category count like any other;
  a note gives their share. A format version above 79 is read by the
  members it has, with a note.

## speedscope

- **Tracks.** One per profile, named by its `name`. No ids. The
  default is the profile at `activeProfileIndex`.
- **Sampled, time unit.** Kind points. The file has no timestamps:
  each sample stands at `startValue` plus the weights before it, and
  a note says so. An empty stack moves the clock and adds no sample.
- **Evented, time unit.** Kind intervals. `O` and `C` events become
  spans; one of no length is a mark. A `C` must close the last open
  frame, events must be in order within `startValue..endValue`, and
  no frame may stay open: otherwise the file is refused.
- **Unit `bytes` or `none`.** Aggregate, bytes or count, sampled or
  evented. An evented profile bills each stretch to the innermost open
  frame. A sampled empty stack is `[no stack]`.
- **Clock.** `seconds`, `milliseconds`, `microseconds`, `nanoseconds`.
  All timed profiles share one clock, from the smallest `startValue`.
- **Names.** Frame `name` (or `(anonymous)`), `file`, `line`. No module.
- **Refused.** Another unit, a fraction of a byte or count, a frame
  index outside `shared.frames`.

## instruments

The XML that `xctrace export` writes, from a file or from a bundle.

- **Tracks.** Table `time-profile`: one track per thread, named as
  Instruments labels it, kind points, unit time. pid, tid and process
  name are recorded.
- **Weight and clock.** The row's `weight` at its `sample-time`, both
  nanoseconds. The weight is the statistical weight that Time Profiler
  gives a sample, not a measured duration.
- **Names.** Frame name, else its address. Module is the binary, file
  the source file. No line. A row without a backtrace is `[no stack]`.
- **Signposts.** Table `os-signpost`, on the clock of the samples. A
  `Begin` and an `End` with the same process, identifier and name are
  one span on the track `signposts · <thread>` (kind intervals); the
  message of the `Begin` is the span's label. An `End` closes the last
  waiting `Begin`, one of its own thread first. An `Event` is a mark,
  `NAME` or `NAME: MESSAGE`. Spans that cross go to `signposts 2 ·
  <thread>` and on, up to 8 tracks.
- **Left out, with notes.** A `Begin` without an `End` or the reverse,
  intervals of no length, intervals that cross more than 8 deep.
- **Default track.** With signposts, the sampled track with the most
  samples.
- **Not read.** Other tables, the sampled line, cores, thread states.
- **Refused.** A document type declaration, a root other than
  `trace-query-result`, two `time-profile` tables, rows in a table
  without a schema, a file with neither a `time-profile` table nor a
  signpost. Several exports of one run may follow one another in one
  file.

```
$ ev-profiler summary frames.xml.gz
     #  kind       unit  samples     weight  name
  >  1  points     time      394  394.00 ms  Main Thread (0x2dd581) (frames, pid: 18170)
     2  intervals  time      593  390.34 ms  signposts · Main Thread (0x2dd581) (frames, pid: 18170)
```

### Instruments bundles

A directory is read only when its name ends in `.trace`, and only on
macOS with Xcode. `ev-profiler` finds `xctrace` with `xcrun --find
xctrace`, or in `/Applications/Xcode.app` when that fails and
`DEVELOPER_DIR` is not set. It runs two exports side by side, of the
`time-profile` and the `os-signpost` tables, and reads their output as
above.

`--run N` chooses a run; on anything but a bundle it is an error.
Without it, a bundle of one run is read and a bundle of several is
refused:

```
ev-profiler: two.trace: the bundle holds 2 runs (1, 2): choose one with --run
```

An export of every run that is too large or too slow says that one
run may fit.

A recording of a process that never ran (an attached `sleep`) fails
with `instruments: no samples, intervals or marks that can be used`. A
run with neither a Time Profiler table nor signposts fails with `no
symbolicated Time Profiler table (schema time-profile)` and the export
command. A run with signposts alone is read as spans. When only the
signpost export fails, the samples are read with a warning on stderr.

## Errors

A failure is one line on standard error and exit status 1:

```
ev-profiler: PATH: FORMAT: what is wrong
```

PATH is `stdin` for `-`. FORMAT is missing when the file could not be
read or recognized, and is `json` when a JSON document is broken or
fits no format. Text formats give a line, JSON and XML a line and a
column.

```
$ printf '{"meta":{"version":24},"threads":[]}' | ev-profiler summary -
ev-profiler: stdin: firefox: this is an unprocessed Gecko profile: it has meta.version and no meta.preprocessedProfileVersion. Load it in Firefox Profiler and save the profile from there
$ printf 'sched:sched_switch: prev_comm=a\n' | ev-profiler summary - --format perf-script
ev-profiler: stdin: perf-script: expected a timestamped perf event with IP, symbol and image on line 1. Export with: perf script --ns -i perf.data -F comm,pid,tid,time,event,ip,sym,dso > perf.txt
$ printf '{"nodes":[1],"samples":[]}' | ev-profiler summary -
ev-profiler: stdin: cpuprofile: invalid CPU nodes at line 1, column 11
```

A recording that parses and holds nothing fails with `no samples,
intervals or marks that can be used`. What a decoder skipped is in
the `Note:` lines of `summary` and in `--json` ([json.md](json.md)).
