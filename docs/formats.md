# Recording formats

All formats produce [the same measurement model](model.md), but not all provide timestamps, weights, thread identities or source locations. Use the following matrix to choose a recording for the question you need to answer. Read a saved export on any supported host; native recorder and bundle dependencies are separate.

| Format | Source | Example acquisition | Measurements |
| --- | --- | --- | --- |
| `pprof` | Go pprof | `go test -bench . -cpuprofile cpu.pprof` | Aggregate track per sample type |
| `folded` | Stack collapse/export | `main;work 3` per line | Aggregate stack weights |
| `sample` | macOS sample | `sample PID 1 -file out.txt` | Aggregate sample counts per thread |
| `perf-script` | Linux perf | `perf record -g` then export (below) | Timed observations per thread/event |
| `chrome-trace` | Trace event writers/Node | `node --trace-event-categories v8 app.js` | Intervals, marks, embedded CPU profiles |
| `cpuprofile` | V8 | `node --cpu-prof app.js` | One timed or aggregate CPU track |
| `firefox` | Processed Firefox Profiler or Samply | Save the processed profile | Thread measurements, interval markers as spans, marker instants |
| `speedscope` | speedscope exporters | Export a profile | Timed observations, spans or aggregate weights |
| `instruments` | Xcode Time Profiler/signposts | `xctrace record --template 'Time Profiler' --output run.trace --launch -- ./app` | Time-weighted samples and signposts |
| `bpftrace` | Maps that bpftrace prints | `bpftrace -q -o out.txt -p PID -e '... { @[kstack, ustack] = count(); }'` | Aggregate track per map with a stack in its key |

`ev-profiler formats` lists names. For recording with the tool itself see [record](cli.md#recording-a-program).

For a Go execution trace from `runtime/trace` or `go test -trace`, use the
[Go trace converter](../tools/go-trace/README.md) to produce a Chrome trace.
It preserves named regions on a separate track for each goroutine.
Use `-syscalls` for syscall intervals and entry stacks, and `-wakes`
for wake-to-run delays and waking stacks. The options can be combined. Add `-source-lines` to retain recorded entry/waking stack source paths and lines; off by default because paths can be private. Physical sites distinguish call locations without changing logical function identities.

## Detection and input

A query accepts a path (including FIFO), stdin `-`, the output directory of `record`, or a macOS Instruments `.trace` bundle. Compression is recognized by gzip magic `1f 8b`, not extension. Concatenated gzip members are joined; spaces, newlines and zero bytes between members are tolerated, other trailing bytes are errors. Only one compression layer is accepted; nested gzip, zstd and xz are refused. Both compressed and decompressed input are bounded. Uncompressed `perf script` text and folded stacks are read in blocks of 8 MiB, so a long recording does not need as much memory as it has text, and `perf script` text has a bound of its own. Whether an input is one of the two is told from its first 8 MiB. One initial UTF-8 BOM is stripped. Text decoders require UTF-8; pprof is binary.

The detector uses the first matching rule, and never falls back after the chosen decoder fails:

1. Case-insensitive `.pprof`, `.prof`, `.pb` extension (one `.gz` ignored), or recognizable pprof binary content (byte below `0x09`, sample types and strings).
2. After leading ASCII whitespace, reject raw perf magic `PERFILE2`, `2ELIFREP` or `PERFFILE`, then empty content.
3. `.folded`/`.collapsed` or `.perf`/`.perf-script` extension.
4. UTF-8 check. A leading `<`, `[` or `{` with a folded stack on its first line takes precedence over structured formats (e.g. `[kernel]`). Otherwise `<` selects XML; `{` or `[` selects JSON below.
5. A macOS sample report header or `Call graph:` line, then perf sample header, then the maps of bpftrace: an entry that starts on the first nonblank line, or on any line if the first nonblank noncomment line is not a whole folded stack. An entry is `@name[` with a stack on the next line, or with `]: INTEGER` or `]:` at the end of the line. Then folded text (semicolon in first nonblank noncomment line). Otherwise unrecognized.

A single-frame folded line like `main 5` is ambiguous; name the file `.folded` or use `--format folded`. Override detection with `--format NAME`; bundle format is always instruments. Positional diagnostics use the content's original whitespace after BOM/decompression so they match editor lines and columns.

| JSON discriminator (precedence order) | Format |
| --- | --- |
| Array or object with `traceEvents` | `chrome-trace` |
| `nodes` without `snapshot` | `cpuprofile` |
| `meta` and `threads` | `firefox` |
| `profiles`, `$schema`, or `shared` without `meta` | `speedscope` |
| `snapshot` | Unsupported V8 heap snapshot |
| `head` | Unsupported legacy CPU/sampling heap layout |
| First object has a `type` that bpftrace writes (such as `map`, `printf` or `attached_probes`), `data` or `helper`, and none of the members above | `bpftrace` |

Objects are syntax-checked through the entire document, even ignored fields; null counts as absent. bpftrace writes one object after another: its first object chooses the format and the decoder checks the rest. Array syntax is handled by the Chrome decoder, which additionally accepts a cut between complete events with an explicit missing-bracket note.

## Limits

Default model and decoder limits are explicit. Exceeding a limit refuses the recording rather than silently dropping measurements; format-specific skip behavior (e.g. oversized trace event ID) is described here. See [`Limits`](../crates/model/src/limits.rs) and [importers](../crates/import/src) for the implementation.

| What | Limit | Message |
| --- | --- | --- |
| input bytes; bytes after gzip | 268,435,456 | `the recording is larger than 268435456 bytes`, `the recording expands to more than 268435456 bytes` |
| perf-script: input bytes without gzip | 4,294,967,296 | `the recording is larger than 4294967296 bytes` |
| samples, marks and diagnostic presentation rows, all tracks | 4,000,000 | `the recording exceeds 4000000 samples and marks` |
| spans, all tracks | 2,000,000 | `the recording exceeds 2000000 spans` |
| functions; physical frame sites (when enabled, including default sites) | 500,000 each | `the recording exceeds 500000 symbols` |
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
| bpftrace: maps; entries of maps that hold a weight | 8,192; 4,000,000 | `more than 8192 bpftrace maps`, `more than 4000000 entries of bpftrace maps` |
| bpftrace: the name of a map | 256 bytes | `the name of a map is longer than 256 bytes` |
| `.trace` bundle: each export | 120 seconds, 268,435,456 bytes | `xctrace export did not finish within 120 seconds` |

Presentation rows also spend this shared record budget; their timestamps are diagnostic data, not additional sample weights. Reader notes are capped at 32 and 4096 bytes per note; excess notes may be dropped. Physical frame sites have the same numerical ceiling as symbols, including default sites. Observed source paths spend the shared name-byte budget. Never infer a complete capture simply because a decoder accepted it.

## Names and source locations

Function keys include logical name, module, known definition file/line and name origin; physical observed sites may additionally identify an instruction or call site (see perf). Legacy and v0 Rust mangling is decoded; other language names are not demangled by this tool. A binary path generally contributes its final component as module. Address-derived names are distinguishable from literal function names and may not match usefully across recordings.

## pprof

One aggregate track per sample type in file order. Use `default_sample_type` or the last type. A time unit (`nanoseconds` to `seconds` and abbreviations) normalizes to ns, byte units normalize to bytes, `count` named `samples` becomes samples, other units are counts. Each positive sample value contributes its weight for that type; zero contributes nothing, negative values are skipped and counted. No clock, spans, marks or thread IDs.

Names use function name, then system name, then address. Module comes from mapping filename. The function's file and `start_line` are definitions. Each `Location.Line` becomes a frame. Earlier entries of a multi-line location explicitly describe inline expansions into the last, containing caller; physical stacks mark these entries `recorded_inline: true` even without source lines or `Mapping.has_inline_frames`. The containing caller, single-line locations and locations without Line entries remain unknown, not confirmed machine calls. This is producer-reported evidence (a folded location may describe one of several symbols), not independently verified code identity. A positive, representable `Location.Line.line` is an observed source line when the file is known. Unknown lines fall back to the definition. `top --by line` and `stacks` retain these sites; function, tree and caller queries still aggregate logical functions. Samples with no locations become `[no stack]`. Address fallback notes count distinct used locations with missing names, once across tracks with positive-weight samples.

A nonzero PC in `[memory_start,memory_limit)` can be normalized to `+0xOFFSET (build ID)` if a build ID of 1–96 visible ASCII bytes exists and `address - memory_start + file_offset` fits. Otherwise keep the absolute address. No binary is opened; the recorded ID is used verbatim. Labels are not read by default (labelled message count is noted); `time_nanos` is retained as advisory capture metadata (absent/zero, duplicate, or structurally valid non-varint wire type is unknown); comments are ignored. Missing sample types, undefined/duplicate IDs or incorrect value-vector length fail.

A Go `goroutineleak/count` profile with a matching period of one and no sample messages retains one aggregate count track with zero recorded weight. Only a known full snapshot reports zero leaks detected by Go's profiler (not proof that no leak exists). An HTTP pprof interval delta can also be empty when unchanged nonzero endpoint weights cancel. The file's type and period do not distinguish these capture modes. Compare known full snapshots with `diff --sort weight`, because a zero total has no defined share. Other empty profiles and profiles whose sample values were discarded still fail.

The optional `ev-profiler-pprof-weights` companion inventories raw signed measurement
values per declared sample type, including zero and sample-free
declarations. It does not resolve call stacks, combine types, convert units
or create a profile. This permits checking signed gross weights and net
without changing the ordinary positive-weight import rules. An empty raw
inventory is not a usable zero-weight stack profile and cannot establish
collector settings or capture mode.

The notes show the capture duration to millisecond precision. For the exact duration in nanoseconds and the sampling period, type and unit, read [`recording.pprof` in JSON](json.md#recording-and-track-metadata). These fields do not give aggregate samples a clock. All named positive periods are reported as recorded metadata, without inferring actual sampling frequency. Go block and mutex profiles can report the same `contentions/count` period despite different configured rates. [Go trace projections](../tools/go-trace/README.md#use-gos-aggregate-pprof-projections-when-a-clock-is-not-needed) can share a generic trace/count header despite differing event selections.

```
$ ev-profiler summary cpu.pprof
cpu.pprof: pprof, 2 tracks, 47 functions

     #  kind       unit     samples  weight  name
     1  aggregate  samples      108     175  samples
  >  2  aggregate  time         108  1.75 s  cpu
...
Note: Period (raw): 10000000 nanoseconds of cpu.
Note: The profile covers 2.028 s.
```
An explicit `--pprof-keep-label KEY=VALUE` input predicate can retain samples
with exactly one unambiguous recorded matching string label. This happens
before stack construction; nonmatching samples' paths are not resolved.
Alternatively, `--pprof-keep-num-label KEY=INTEGER` matches an explicit raw signed numeric value with absent/empty unit only. An omitted numeric field, string label or nonempty unit does not match; no coercion or unit conversion is applied. Default imports do not interpret label contents. The separate `pprof-num-labels` command inventories explicit unitless numeric values of the requested key for one raw sample type with the same label-validation rules, but does not build a call-path model or validate location references. It bounds raw input sample messages by the configured record limit and eligible distinct values by 4096, independent of output row limit. Invalid or ambiguous labels
in filtered samples are counted as unresolved rather than guessing.

## folded

The input has one positive integer weight after the final whitespace of each nonblank noncomment line. Frames are separated by `;`, root first; frame names can contain spaces. Each line is one aggregate record; the track `All stacks` has unit count. No module, source, clock or thread IDs. Reject missing/zero/fractional weights or empty frames.

## sample

Reads `Call graph:` from the macOS report for sample observations, one aggregate samples track per thread row (tid recorded, pid absent). The tree contains inclusive counts. Subtract the sum of child counts from each node; positive remainder becomes that node's own sample. Thread-row remainder becomes `[no stack]`. A row such as `main  (in demo) + 52  [0x100003f24]  demo.c:12` gives name, module, file and a recorded positive source line, not PC/offset; the line is kept in physical stacks and line grouping, not a logical function definition; a bracketed PC substituted for `???` is an absolute address identity. The recognized first-line header can declare a positive integer sampling interval in milliseconds; this is advisory metadata, never attribution or a measured clock. Unknown or malformed headers do not change import success. Counts include waiting threads and cannot be converted to elapsed CPU time. Summaries are not used for attribution. The optional Binary Images footer supplies a bounded advisory module and Mach-O UUID catalog. Image addresses and paths are not retained, architecture is unknown (the process header is not per-image), and catalog differences do not change function matching. Recorded source paths are retained and can contain private directory names; review outputs before sharing. Waiting threads also contribute observations, and default track is the one with most retained sample rows, not necessarily main or the largest observation count; repeated paths can contribute separate rows. Each graph heading becomes a separate track even if its recorded numeric thread ID matches another heading. Inspect the track list and explicitly select the sections you want; [the repeated-thread-heading example](provenance.md#when-one-recorded-thread-id-has-several-headings) illustrates why. Refuse missing/empty graph, child totals exceeding parent, bad counts or odd/skipped indentation.

## perf-script

Export the recorded stack data with:

```sh
perf script --ns -i perf.data -F comm,pid,tid,time,event,ip,sym,dso > perf.txt
```

Tracks are timed observations grouped by command, thread ID and event, each sample weighs one (unit samples). Optional period is ignored with a note. The timestamp is seconds with one to nine decimals. PID appears for PID/TID export. Idle tid 0 is separated by CPU when available: record `--sample-cpu` and include `cpu` after `tid` in the field list. Some captures lack CPU information; requesting it then fails.

Symbols omit `+0xOFFSET`; `[unknown]`, `??` and `???` become absolute PCs. The image is the module minus ` (deleted)`, unknown image means empty module, marked inline frames inherit their caller's module. Headers need comm/tid/time/event and frames need ip/sym/dso; pid/cpu/period optional. Blank and `#` lines are skipped. A sample whose stack perf could not read, a header followed by a blank line, is charged to `[no stack]` with a note. An export where no sample has a stack fails, as do other unsupported tracepoint text and a missing symbol or image, with a line number and export command.

### Source locations

Add `-F +srcline` to the export (and `--full-source-path` when supported) to obtain indented `file:line` after frames. The leaf's location is an observed instruction; outer locations are observed call sites. `top`, `tree`, `callers` aggregate logical functions, while `stacks` retains physical locations. `top --by file` and `top --by line` attribute the actual source sites. A known definition can be used when a recorded observed location is unavailable. A zero line is unknown; `??:0` and hex address pseudo-sources (such as `[kernel][ffffffff81234567]`) give no source location. Perf can report only basenames, in which case unrelated `mod.rs` files may group together. Private source paths require review before sharing. Physical stack frames retain positive `recorded_inline: true` from perf's explicit `(inlined)` image marker or a bare frame followed by a source line ending in `(inlined)`, even if the source location or inherited module is unknown. An ordinary unknown image is not inline evidence. Unmarked frames remain unknown; these markers are producer-reported evidence, not independently verified machine calls. Logical function identities and weights are unchanged. Perf's `--no-inline` keeps inline work with the enclosing function.

## chrome-trace

Read intervals and marks per `(pid,tid)`, in that order, with time unit ns after converting microsecond `ts`/`dur`. Thread/process metadata names come from `M` events; missing IDs default to zero. IDs must be integers (including integer-valued quoted/float forms such as `"7"`, `7.0`, `7e0`), nonintegers are skipped and noted. `X` or `B`/`E` pairs form spans; `E` closes the most recent open `B` on the thread regardless of its name. Names and categories become function names and modules. Marks are `i`, `I`, `R` and zero-length spans. Overlapping unnested spans go to extra tracks with notes.

`Profile`/`ProfileChunk` produces a per-thread/profile points track named `<thread> · CPU <id>`, starting from the `Profile` event timestamp. `CpuProfile` events use `<thread> · CPU` and their `startTime` or event timestamp. Both read like [cpuprofile](#cpuprofile) with sample-count weight. Other phases (counters, flows, async), malformed/negative timing records, unmatched begin/end and empty or broken embedded CPU profiles are skipped and counted. Reject no usable data. A root array may omit its closing bracket only after complete events (with a note); a cut within an event or incomplete object with `traceEvents` fails. Default track may be the embedded CPU track if it has the most samples.

## cpuprofile

One `JavaScript` track, no spans/marks/thread IDs. With `samples` and `timeDeltas`, points of weight 1 at `startTime` plus cumulative microsecond deltas; with only `samples`, aggregate count per sample; otherwise aggregate `hitCount` per node. Function name defaults `(anonymous)`, URL or `script <scriptId>` is file, `lineNumber + 1` gives line, module unknown. `(idle)` samples count and are noted. Samples outside stated bounds are kept with note. Refuse invalid node links, cycles, two parents, multiple roots, mismatched samples/deltas or no usable counts.

## firefox

One track per processed thread in file order. Name incorporates process and thread labels and IDs when known, including integer or digit-string PID/TID. Default preferred thread is the first `meta.initialSelectedThreads`. `weightType` absent or `samples` means point/sample weight; `bytes` means point/bytes; `tracing-ms` means time intervals. Use `weight` or one; missing stacks and zero weights are dropped with notes. `time` or `timeDeltas` is ms; negative clock starts are rebased with a note. Names use function (or `(unnamed)`), library or resource as module, file and line when present.

The `line` of a row of `frameTable` is the line that was sampled, or in a caller the line of the call. It is an observed line in the file of the function of that row, which `sources` names in newer files and `fileName` in older ones. Without such a file the line is unknown. The function's own `lineNumber` is where it starts. Files have it for JavaScript functions, and for others when symbolication supplied it. For all of them it stays the definition, and a frame has it, as a symbol line, only when the frame has no line of its own. A `line` of zero, a negative one, `null`, or one whose flag says that it is not set is unknown. Lines are kept in physical frame sites: `top --by line` and `stacks` show them, `folded` can have several lines for one sequence of names, and the answers about functions, trees and callers are what they are without them. In a file with source maps the lines are those of the generated source, as the files of functions are: `originalLocation` is not read.

A frame with an `inlineDepth` above zero, or with the flag `IsInlined` in files whose frames have flags (version 71 and later), is marked `recorded_inline`, with or without a line. The format defines these as the functions that symbolication found inlined at an address; the outermost one there has depth zero. Any other frame stays unknown: a file that was not symbolicated has depth zero everywhere, and so does one from a recorder that does not look for inlined calls.

Neither makes a file fail. A value in a `line` or `inlineDepth` column that is neither `null` nor an integer of 32 bits is unknown, and so are all of a column that does not have one for each row of its table, with a note. A file that exceeds a [limit](#limits) on functions and frame sites, call paths or the bytes of names is read again without the lines and the inline evidence of all frames, with a note of the limit. When it still exceeds one, its spans give way as described below and the lines are tried again. Where the lines or the spans fit, but not both, the spans stay.

Interval markers become [spans](model.md#spans-and-coverage), so `spans` lists them and `--during` selects by them. They go on a track named `markers · <thread>` with the pid and tid of the thread, because spans and samples cannot share a track. These tracks follow those of all threads in the numbering. A thread that holds nothing but intervals has only its markers tracks, so each thread after it is numbered one lower. The event of these tracks is `markers`, so `--track all` does not add them to threads that hold `tracing-ms` intervals. Intervals of one thread that cross go to `markers 2 · <thread>` and so on, up to eight tracks.

| Marker phase | Result |
| --- | --- |
| 0, instant | A mark on the track of the thread |
| 1, interval | A span, or two marks when it takes no time |
| 2, start only, and 3, end only | An end closes the last open start of the same name on the thread, in the order of the table, as Firefox Profiler does. The pair is a span, or two marks when it takes no time or ends before it starts. A start or an end without the other half stays one mark: no time is made up for it. |

An interval that finds no track also stays two marks, and a note counts these: it crosses others or is nested too deep on all eight, or the recording has all the [tracks](#limits) it may have, which earlier threads take first. Marks that stand for one end of an interval have names ending in ` (start)` or ` (end)`. The default track is the thread that it would be without the spans; for a thread that holds nothing but intervals it is its first markers track.

The label of a span, which `--labelled` selects by, is the text under `name` in the payload (`data`) of its marker. For a start and an end it is that of the end, or else of the start, as in Firefox Profiler. In a payload of type `Text` a number there is the place of the text in the strings, as newer files write it; any other value gives no label. Labels over 4,096 bytes each, or 32 MiB of different ones together, are left out with a note, and so are those of a thread whose `data` does not have a row for each marker.

Spans do not make a file exceed a [limit](#limits). One that does with its labels, such as that on the bytes of all names, is read without them, and if it still does, every interval stays two marks. A note says which limit it was.

Spans are the intervals that the file holds, and not always those that Firefox Profiler shows. It derives some from several markers: for network loads it joins the markers with the status `STATUS_START` and `STATUS_STOP` by the `id` in their payloads. Here these are two spans, so `--during NAME --slowest 1` can answer for a part of a load.

Counters, allocation tables and the rest of marker payloads are not imported. Idle-category samples count and their share is noted. Versions above 79 are read by available members with a note. Raw Gecko profiles must be saved through Firefox Profiler first. Other time units, negative/comparison weights and unknown weight types fail.

## speedscope

Each named profile becomes a track and `activeProfileIndex` selects preferred. No thread IDs. Timed units are seconds/ms/us/ns; all timed profiles share an origin from the smallest `startValue`, which can lie below zero: `origin_ns` and `--anchor` use the file's own times. Two values are rounded to whole nanoseconds, that `startValue` and each time's distance from it, so a time with a fraction of a nanosecond can be up to 1 ns off. For time-unit sampled profiles, there are no native timestamps: infer point position from `startValue` plus preceding weights and report that fact. Empty sampled stacks advance the clock without a record. Evented time profiles convert O/C to spans (zero-duration to marks); closes must match the last open frame, events are ordered within range and no frame can remain open.

For units `bytes` or `none`, both sampled and evented profiles are aggregate bytes/counts respectively; evented stretches bill the innermost frame, sampled empty stacks become `[no stack]`. Names from shared frame name (or `(anonymous)`), file, line, no module. Reject unsupported unit, fractional bytes/counts and invalid frame indices.

## instruments

Reads the XML export(s) of Xcode. `time-profile` provides point tracks per thread with pid/tid/process identity. Weight and sample-time are ns; time weight is statistical, not measured duration. Frame name or address, binary module and source file basename, with positive sampled source lines (up to ten ASCII digits fitting u32) retained in physical frame sites. Invalid, missing, duplicate or zero lines are unknown. A frame definition with one literal `inlined="true"` attribute retains positive recorded inline evidence, including through frame/backtrace references; missing or ambiguous metadata remains unknown. The evidence does not require a known source line and is not proof of a separate machine call, elapsed duration or independently verified executable identity. Logical function identities and aggregate weights are unchanged. Full Instruments source paths remain private. Missing backtrace becomes `[no stack]`.

`os-signpost` creates timed span tracks on the same clock. Begin/End with matching process, identifier and name form a span; Begin message is its label. End closes most recent matching Begin, preferring same thread. `Event` becomes a mark (`NAME` or `NAME: MESSAGE`). Crossing spans split into additional `signposts N · <thread>` tracks up to eight. Unmatched pairs, zero-duration intervals and intervals crossing beyond eight levels are omitted with notes. Signpost-aware default track is the sampled track with most samples.

Other tables, cores and thread states are ignored in ordinary Time Profiler/signpost exports. Reject DTD, unexpected root (not `trace-query-result`), multiple time-profile tables, schema-less table rows or absence of useful time-profile/signpost content. Concatenated exports of one run are accepted.

```
$ ev-profiler summary frames.xml.gz
     #  kind       unit  samples     weight  name
  >  1  points     time      394  394.00 ms  Main Thread (0x2dd581) (frames, pid: 18170)
     2  intervals  time      593  390.34 ms  signposts · Main Thread (0x2dd581) (frames, pid: 18170)
```

### Offline hitch/update exports

Two concatenated XML exports, one `hitches` and one `hitches-updates`, form a span-only Instruments recording. Use only exports from the same original capture and run. The importer checks the run number, schema column names/types, typed file-local references, and exact device-session/PID/display/swap identity. It selects unique containment-level-zero outer updates, excludes system hitches, and reports unmatched or ambiguous joins. Distinct simultaneously active updates are placed on separate interval lanes as needed. The span name is qualified by PID, device session and display; the label carries swap, surface, hitch count and summed hitch duration. No CPU thread identity is inferred. See [the query example](cli.md#app-update-intervals-associated-with-instruments-hitches).

This pair accepts at most 1,000,000 rows, 4,000,000 IDs and 64 MiB of cell text per export, subject to the common input/model limits. Missing tables, incompatible schema, malformed IDs/references or different runs fail. A valid but unmatched pair reports that no app update was matched rather than yielding an empty model. Default Time Profiler and signpost export and import behavior is unchanged.

### Instruments bundles

Only `.trace` directories on macOS with Xcode are read directly. The tool locates `xctrace` using `xcrun --find xctrace`, with an `/Applications/Xcode.app` fallback when no `DEVELOPER_DIR` is set; export time-profile and os-signpost tables in parallel. Multiple runs require a one-based `--run N`; too-large/slow exports across runs may fit when selecting one. The same flag is invalid for non-bundles.

```
ev-profiler: two.trace: the bundle holds 2 runs (1, 2): choose one with --run
```
A signpost-only run is valid; an export with no useful samples, intervals or marks fails (including a completely idle attached sleep). A missing symbolicated Time Profiler table and no signposts fails with export guidance. If just the signpost export fails, the sample profile opens with a warning. Standard [`record`](cli.md#recording-a-program) exports are regular files and can be moved to Linux without the bundle. To export one run manually, use a new output path:

```sh
xcrun xctrace export --input run.trace \
  --xpath '/trace-toc/run[@number="1"]/data/table[@schema="time-profile"]' \
  --output profile.xml
ev-profiler summary profile.xml
```

Replace the run and table as needed (use `os-signpost` for signposts).

## bpftrace

Reads the text and the JSON (`-f json`) output of bpftrace. [The recipes](../tools/ebpf/bpftrace.md) have tested one-liners. Each map whose key holds a stack becomes one aggregate track with the name of the map, in the order of the output. The name is also the event of the track, so `--track all` does not add up two maps. No clock and no thread IDs.

**Units come from the last word of the map's name**, after the last `_`: `ns`, `us` and `ms` are time and are converted to ns, `bytes` is bytes. Any other map is a count. The output does not say what was summed, and a sum of nanoseconds looks like a sum of bytes. A note says so for every recording.

| Map | Track |
| --- | --- |
| `@offcpu_ns[kstack, ustack, comm] = sum(...)` | time |
| `@alloc_bytes[ustack] = sum(...)` | bytes |
| `@[kstack] = count()`, `@faults[ustack, comm] = count()` | count |

**Keys.** A key holds one or two stacks, in any order, and any scalar parts. The program's stack calls the kernel's. The output does not mark the sides, so all keys of a map together have to show them. A stack is the kernel's if it has a function through which the kernel is entered, such as `el0t_64_sync` or `entry_SYSCALL_64_after_hwframe`, in any key. Without one, the address of the innermost function counts, if most keys have it: the kernel has the upper half. Addresses further out do not count, because a broken chain of frame pointers in a user stack can end in any number. When the keys show nothing, for example with `kstack(5)`, or contradict themselves, the first stack is read as called by the second, with a note. Write `kstack, ustack` in this order. Two stacks of the same side are not one call path, and the map is left out.

The scalar parts are frames outside the stack, with the module `[map key]`: `--focus` then selects a command or a system call. They are not turned into process or thread IDs, because the output does not say which number is which. Parts that stand side by side, as in `comm, pid`, are one frame, `app, 7`: a string can hold a comma too. A string with a line break, such as from `str(args.buf)`, is read in the text form, where only a stack is indented. In JSON it looks like a stack, and the map is left out. bpftrace does not escape strings in text: one that holds `]: 5` and a line break is refused where the rest of its key shows it, but a string that was made to look like whole entries cannot be told from them. Do not put strings of programs that you do not trust into the key of a text. A key with empty stacks becomes `[no stack]`.

**Stacks.** Functions lose their `+OFFSET`, unresolved addresses are absolute-address names. bpftrace demangles C++, which takes the older Rust mangling half apart (`core::ptr::drop_in_place$LT$u8$GT$::h0123456789abcdef`). The rest is done here and the hash is dropped, so that two builds compare. The default stack mode has no modules. `ustack(perf)` and `kstack(perf)` add them, in the text form only. The modes `raw` and `build_id` are not read. There are no source lines. bpftrace looks user functions up when it prints: a note counts the stacks without one name, which is what a process that ended too early leaves.

**Values.** Each positive integer is a weight. Zero adds nothing, and negative values are skipped with a note. These are left out as a whole, each with a note: maps without a stack in the key (such as the `@start[tid]` of a latency script), maps of which one key cannot be read, and the values of `hist()`, `lhist()`, `stats()`, tuples, strings and stacks. JSON also marks `avg()`. Text does not, and neither form marks `min()` and `max()`: **they look like a count and are read as one**. Do not aggregate by stack with them.

**Print each map once, at the end.** `print(@a)` at an interval repeats what was there before, unless `clear(@a)` follows, and bpftrace prints every map again when it exits. A sum of such prints counts events more than once, so a second print is refused where it can be told: when the map comes again after an empty line, other output or another map, when a value is smaller than the one before it (a print is sorted), and in JSON always. What cannot be told is a text with prints that follow one another while the values grow. It looks like one print of several processes, whose equal stacks bpftrace keeps apart. The entries are then added up, and a note says how many repeat a key.

**Text or JSON.** Prefer text. JSON has no spaces in its keys: `operator new(unsigned long)` is written `operatornew(unsignedlong)`, and names then do not match those of another recording. But JSON records the values that a full map lost, as `helper_error`, and lost events, as `lost_events`. A note then says that it is not known whether the maps are complete: a lost value can make a sum too small, and a lost end of an interval can make another too large. The text form prints these warnings on the terminal only. Neither shows a `print(@a, 5)` that kept five entries.

Reject a file without a readable map, a key without an end and JSON that is cut short. A cut between two entries of a text file cannot be seen.

```
$ ev-profiler summary workload.txt
workload.txt: bpftrace, 5 tracks, 86 functions

     #  kind       unit   samples      weight  name
     1  aggregate  bytes        2    1.05 MiB  @alloc_bytes
  >  2  aggregate  count       14         269  @faults
     3  aggregate  count       14        1074  @syscalls
     4  aggregate  time         2   234.57 ms  @offcpu_ns
     5  aggregate  bytes        1  256.00 KiB  @io_bytes
...
Note: The unit of a map comes from its name, and its values are taken as counts or sums: the output says neither.
...
Note: Map @io_size is left out: its values are not integers, and only a count or a sum is a weight.
Note: Map @on is left out: its key holds no stack.
```

## Errors

Format errors return 1 and print a contextual single stderr diagnostic:

```
ev-profiler: PATH: FORMAT: what is wrong
```
Path is `stdin` for `-`; format may be absent if unrecognized/unreadable, `json` for malformed or unrecognized JSON. Text diagnostics use line numbers; JSON/XML diagnostics line and column. For example:

```
$ printf '{"meta":{"version":24},"threads":[]}' | ev-profiler summary -
ev-profiler: stdin: firefox: this is an unprocessed Gecko profile: it has meta.version and no meta.preprocessedProfileVersion. Load it in Firefox Profiler and save the profile from there
$ printf 'sched:sched_switch: prev_comm=a\n' | ev-profiler summary - --format perf-script
ev-profiler: stdin: perf-script: expected a timestamped perf event with IP, symbol and image on line 1. Export with: perf script --ns -i perf.data -F comm,pid,tid,time,event,ip,sym,dso > perf.txt
$ printf '{"nodes":[1],"samples":[]}' | ev-profiler summary -
ev-profiler: stdin: cpuprofile: invalid CPU nodes at line 1, column 11
```
A valid recording with no usable measurements or marks is refused. Inspect reader notes in summary/JSON instead of assuming skipped information was present or had zero cost.
