# Import: format detection

How a path, or a buffer of bytes with a name hint, becomes a decoder
choice. The decoders themselves are specified elsewhere:

| Decoder | Spec |
| --- | --- |
| Folded stacks, macOS `sample`, Linux `perf script` | `import-stacks.md` |
| Instruments Time Profiler XML, `.trace` bundles | `import-instruments.md` |
| JSON formats (Chrome trace, `.cpuprofile`, speedscope, Firefox) | `import-json.md` and the specs it names |
| Frame recording | the frame recording spec (the old log is in `frames-old.md`) |

Rule ids are stable. Tests cite them as `DETECT-n`.

## Terms

- **Name hint**: the final component of the path, used only for the
  extension rules and the `perf.data` refusal. See DETECT-13.
- **Payload**: the bytes after gzip decompression, BOM removal and removal
  of leading whitespace. Decoders receive the payload.
- **Limit**: 268,435,456 bytes (256 MiB). The same number bounds the file
  on disk and the decompressed bytes.

## Order of checks

```mermaid
flowchart TD
    path[path] --> dir{directory?}
    dir -- yes --> trace[.trace bundle import]
    dir -- no --> reg{regular file, size within limit?}
    reg -- no --> reject[reject]
    reg -- yes --> gz[gunzip if gzip magic, bounded]
    gz --> bom[strip one UTF-8 BOM]
    bom --> frames{frame recording header?}
    frames -- yes --> fl[frame recording decoder]
    frames -- no --> ws[trim leading whitespace]
    ws --> perfdata{perf.data magic or name?}
    perfdata -- yes --> refuse[refuse with export command]
    perfdata -- no --> empty{empty?}
    empty -- yes --> reject
    empty -- no --> ext{extension rule?}
    ext -- yes --> forced[folded or perf script decoder]
    ext -- no --> sniff[content sniffing]
```

Content sniffing, in order: `<` means Instruments XML, `{` or `[` means
JSON, then (UTF-8 text only) macOS `sample`, `perf script`, folded
stacks. The first match wins and is final.

## Rules

### Entry points

**DETECT-1.** There are two entry points with the same result type (a
frame recording or a stack profile). One opens a path. The other decodes
bytes already in memory together with a name hint. The second one starts
at DETECT-17 and skips the file system and gzip rules. It takes the name
hint from the caller, already lowercased, and still removes one trailing
`.gz`. The recorder uses it with the name hint `recording.perf` to force
the `perf script` decoder on the output of its own `perf script` run.

**DETECT-2.** Every error from the path entry point is prefixed with the
path as the user gave it, then `: `, then the message. Example:
`run.txt: empty recording`.

**DETECT-3.** No decoder is tried after another one failed. The first
decoder chosen by the rules below owns the input. Its error is the final
error.

### Path handling

**DETECT-4.** The file status is read following symbolic links. If that
fails, the error is the operating system's message (for example "No such
file or directory").

**DETECT-5.** A directory is handed to the `.trace` bundle import
(`import-instruments.md`, BUNDLE rules) without reading anything from it.
This holds for every directory, whatever its name. The bundle import
does its own name check.

**DETECT-6.** A path that is neither a directory nor a regular file
(FIFO, socket, device) is rejected. Consequence: standard input and
shell process substitution do not work.

**DETECT-7.** A regular file larger than the limit on disk is rejected
before it is opened for reading. A file of exactly 268,435,456 bytes is
accepted. For a gzip file this is the compressed size.

**DETECT-8.** DETECT-6 and DETECT-7 share one message. It must tell the
user that the input has to be a regular file and state the size cap.
Old wording: `choose a regular profile file up to 256 MiB`.

### Reading and gzip

**DETECT-9.** The input is gzip when its first two bytes are `1F 8B`.
Only the content decides. A `.gz` name on plain content does not trigger
decompression. Gzip content under any name is decompressed.

**DETECT-10.** All gzip members are decompressed and their outputs are
concatenated (multi-member files as produced by `cat a.gz b.gz` or by
`bgzip`).

**DETECT-11.** Decompression stops as soon as the output exceeds the
limit and fails. The reader never holds more than limit + 1 bytes of
output, whatever the compression ratio. The message must state the limit.
Old wording: `profile exceeds 268435456 bytes`.

**DETECT-12.** The same output bound applies to input that is not gzip.
For files DETECT-7 already guarantees it. It matters for the in-memory
and pipe sources (recorder output). A test pins both paths with a limit
of 6 bytes: the 7 bytes `profile` fail whether they arrive plain or as
the output of a gzip stream.

**DETECT-13.** A truncated or corrupt gzip stream is an error, never a
partial result. A test pins that a valid gzip file with its last byte
removed fails. The message says the profile cannot be read and carries
the decoder's cause. Old wording: `cannot read profile (<cause>)`.

**DETECT-14.** Only one layer of gzip is removed. A gzip file inside a
gzip file ends as a non-UTF-8 payload and fails at DETECT-27.

### Name hint

**DETECT-15.** The name hint is the final path component, converted to
text lossily, ASCII-lowercased, with one trailing `.gz` removed. The
`.gz` is removed whether or not the content was gzip. Examples:

| File name | Name hint | Extension |
| --- | --- | --- |
| `Run.Folded` | `run.folded` | `folded` |
| `run.perf-script.gz` | `run.perf-script` | `perf-script` |
| `profile.folded.gz` | `profile.folded` | `folded` |
| `PERF.DATA.GZ` | `perf.data` | `data` |
| `.folded` | `.folded` | none |
| `capture` | `capture` | none |

**DETECT-16.** The extension is the text after the last `.` of the name
hint. A name with no `.`, or whose only `.` is its first character, has
no extension.

### BOM, frame recording, whitespace

**DETECT-17.** One UTF-8 byte order mark (`EF BB BF`) at the very start
of the decompressed bytes is removed. A BOM that follows whitespace is
not removed.

**DETECT-18.** Next comes the frame recording check. If it matches, the
input goes to the frame recording decoder and none of the rules below
apply. This check runs before the extension rules, so a frame recording
named `x.folded` is still a frame recording. It works for plain,
gzip-compressed and BOM-prefixed files alike.

The old tool recognized its own frame log this way: the first line
(within the first 2048 bytes) starts, after optional leading ASCII
whitespace, with `{`, parses as a JSON object, and has a string field
`format` whose value starts with `ev-ui/self-profiler/`. Only the
`format` field counts:

| First line | Frame log? |
| --- | --- |
| `{ "format": "ev-ui/self-profiler/v1" }` | yes |
| `{"name":"ev-ui/self-profiler/v1"}` | no, goes on to JSON detection |

The charter replaces that log with a new frame recording format. Its
spec defines the new signature. This spec only fixes the position of the
check: after BOM removal, before everything else.

**DETECT-19.** Leading ASCII whitespace (space, tab, line feed, form
feed, carriage return) is removed. All rules below look at the result,
and the chosen decoder receives the result.

### perf.data refusal

**DETECT-20.** The input is refused as a raw `perf.data` file when either
holds:

- the payload starts with the 8 bytes `PERFILE2` or `2ELIFREP` (the
  perf.data magic in either byte order), or
- the name hint is exactly `perf.data`.

The name test does not look at the content: a text file named
`perf.data`, `Perf.Data` or `perf.data.gz` is refused too. This rule
runs before the empty check and before the extension rules.

**DETECT-21.** The refusal message tells the user to export the samples
as text and contains this command verbatim (PERF-24 in
`import-stacks.md`):

```
perf script --ns -i perf.data -F comm,pid,tid,cpu,time,event,ip,sym,dso > perf.txt
```

Old wording: `export perf.data with <command>`. A test pins that the
message contains `perf script` for both magics.

### Empty input

**DETECT-22.** A payload of zero bytes is rejected. Because of DETECT-19
a file of only whitespace is empty. Old wording: `empty recording`.

### Extension rules

**DETECT-23.** When the extension is one of the following, the decoder
is forced and content sniffing is skipped:

| Extension | Decoder |
| --- | --- |
| `folded`, `collapsed` | folded stacks |
| `perf`, `perf-script` | `perf script` |

The payload must be valid UTF-8, else the error of DETECT-27.

The reason is pinned by tests: folded stacks and `perf script` lines can
legally start with `<` or `[`, which sniffing would read as XML or JSON.

```
<app::Foo as core::fmt::Debug>::fmt;write 2
```

Named `profile.folded`, `profile.collapsed` or `profile.folded.gz`, this
decodes as folded stacks with total weight 2.

```
[worker] 7/7 [000] 1.100: cpu-clock:u: 10 run (worker)
```

Named `run.perf`, this decodes as one `perf script` sample. The same
holds for a command `<app>` in a file named `run.perf-script.gz`.

**DETECT-24.** No other extension has any effect. `.xml`, `.json`,
`.txt`, `.sample`, `.trace` on a regular file and all others fall through
to content sniffing.

### Content sniffing

The rules run in this order. The first one that matches decides.

**DETECT-25.** First byte `<`: Instruments Time Profiler XML
(`import-instruments.md`). This works on every platform. The XML decoder
does its own UTF-8 check.

**DETECT-26.** First byte `{` or `[`: the JSON importers. Detection ends
here. The JSON spec decides between its formats and owns the errors. The
JSON side receives the payload (BOM and leading whitespace already
removed), not yet checked for UTF-8. Example: the payload `{` fails
inside JSON detection.

**DETECT-27.** Every remaining decoder reads text, so from here on the
payload must be valid UTF-8. The same requirement applies to a decoder
forced by DETECT-23. A payload that fails it is rejected. The message
must say that a UTF-8 recording or a gzip export is expected. Old
wording: `expected a UTF-8 recording or gzip export`. Example: the
single byte `FF` with the name `capture` fails here.

**DETECT-28.** macOS `sample` text, when either holds:

- the payload starts with `Analysis of sampling ` (with the trailing
  space), or
- some line, after trimming whitespace on both sides, is exactly
  `Call graph:`.

**DETECT-29.** `perf script` text, when the first line that is neither
blank nor a `#` comment (after trimming both sides) is a valid sample
header as defined by PERF-4 in `import-stacks.md`.

**DETECT-30.** Folded stacks, when the first line that is neither blank
nor starts with `#` (after trimming leading whitespace) contains a `;`.
Only that one line is examined.

**DETECT-31.** Anything else is rejected as unrecognized. The message
must say the profile was not recognized and, because a raw or badly
exported perf capture is the most likely cause, contain the export
command of DETECT-21. Old wording:
`unrecognized profile. For Linux perf, export with <command>`.

### Error content

**DETECT-32.** Messages produced by detection never contain bytes of the
input. They may contain the user's path (DETECT-2), an operating system
error, and fixed text.

## Examples

All with a name hint that has no extension rule (`capture`), unless a
name is given.

| Payload | Result |
| --- | --- |
| `foo;bar 5` | folded stacks: one aggregate track, total 5 |
| `plain text` | DETECT-31 error |
| empty | DETECT-22 error |
| `{` | handed to JSON, which rejects it |
| byte `FF` | DETECT-27 error |
| `PERFILE2\0\0` | DETECT-20 refusal |
| `2ELIFREP` | DETECT-20 refusal |
| `main 5` | DETECT-31 error (no `;`), accepted when named `x.folded` |
| `<trace-query-result>...` | Instruments XML |
| text containing a line `Call graph:` | macOS `sample` |
| gzip of `profile` | read yields the 7 bytes `profile` |

## Limits

| What | Limit | Rule |
| --- | --- | --- |
| File size on disk | 268,435,456 bytes | DETECT-7 |
| Decompressed or plain bytes read | 268,435,456 bytes | DETECT-11, DETECT-12 |
| Gzip layers | 1 | DETECT-14 |

## Weaknesses and open questions

1. **The cap is small for text formats.** `perf script` text and xctrace
   XML are verbose. A capture of a few minutes on a many-core machine
   passes 256 MiB. The cap exists because the whole payload is held in
   memory. The line formats could be decoded as a stream with a much
   higher byte cap, since the model already bounds records, symbols and
   call paths. The charter wants scale targets set from measurement.
2. **No standard input, FIFO or process substitution** (DETECT-6).
   `perf script ... | profiler -` is the natural Linux workflow and is
   impossible. The in-memory entry point already exists.
3. **Only gzip.** `zstd` and `xz` are common for perf exports. A zstd
   file fails with the UTF-8 message, which does not name the real
   problem.
4. **pprof has no slot.** The charter adds Go pprof (gzip-compressed
   protobuf). After gunzip it is binary without a magic number, so the
   current order ends in the DETECT-27 UTF-8 error. The new detection
   needs a rule for it before DETECT-27, by attempted decode or by
   extension (`.pprof`, `.prof`, `.pb.gz`).
5. **Folded detection needs a `;` in the first data line.** Single-frame
   files (`main 5`) and files whose first stack has depth 1 are
   unrecognized without a `.folded` name. Files whose first frame starts
   with `<`, `{` or `[` are sent to XML or JSON without that name and
   fail with an unrelated error.
6. **`perf script` detection looks at one line only.** A warning or
   banner line before the first sample makes the file unrecognized.
   A command that starts with `[` or `<` needs the `.perf` name.
7. **The `perf.data` name test ignores content** and runs before the
   empty check. A valid text export that the user named `perf.data` is
   refused with advice to run the export again. The older `PERFFILE`
   (version 1) magic is not recognized and ends in the UTF-8 error.
8. **`sample` detection is broad.** Any text with a line `Call graph:`
   is claimed, wherever the line is.
9. **Forced decoders hide better answers.** A speedscope JSON file named
   `x.folded` gets a folded-stacks error. The error could mention that
   the extension forced the choice.
10. **Any directory is treated as a trace bundle.** On Linux a plain
    directory gets "export the trace on a Mac", which is misleading.
    The bundle import checks the extension on the canonical path, so a
    symbolic link named `x.trace` to a directory without that extension
    is refused, and a link `x` to `y.trace` is accepted.
11. **UTF-16 is not handled.** PowerShell redirection writes UTF-16 by
    default. Such files fail with the UTF-8 message, which is at least
    accurate.
12. **The unrecognized message names only perf.** It does not list the
    supported formats or the extensions that force a decoder.
13. **Line numbers shift.** Decoders see the payload after DETECT-19, so
    a file that starts with blank lines reports line numbers lower than
    an editor shows.
14. **Trailing bytes after the last gzip member** were handled by the
    gzip library and are not pinned by a test. The library treats them
    as the start of another member and fails. Some tools pad archives
    with zero bytes. Decide whether to accept that.
15. **Size is checked before decompression is known.** A 300 MiB plain
    file and a 300 MiB gzip file get the same "choose a regular file"
    message, which does not say which bound was hit. The two conditions
    of DETECT-8 deserve separate messages.
16. **Whitespace before the frame recording header.** The old check
    looked at the first line only, so a frame log that starts with a
    blank line is not recognized and goes to JSON. A first line longer
    than 2048 bytes is not recognized either. The new frame recording
    spec should state its own rule.

## Changes in the rewrite

The rules above record the old behavior. The new detection keeps them
except where a rule below says otherwise. These rules win.

**DETECT-33.** A caller can name the format. Then no extension rule and
no sniffing runs: the named decoder owns the input. Gzip, the BOM rule
and the limits still apply. This is the answer to inputs that sniffing
cannot tell apart (weaknesses 5, 6 and 9).

**DETECT-34.** pprof is checked after the frame recording check and
before leading whitespace is removed, because a profile message usually
starts with byte `0A`, which is a line feed. The input is pprof when
either holds:

- the extension is `pprof`, `prof` or `pb` (after `.gz` is removed), or
- the bytes hold a control byte below `09` and pass the look of PPROF-1.

**DETECT-35.** Replaces DETECT-6. Anything that is not a directory is
read, up to the limit. A FIFO or process substitution works. The size
check before reading (DETECT-7) applies to regular files only; the bound
on bytes read (DETECT-12) applies to everything.

**DETECT-36.** Replaces DETECT-8. Two messages: one says the file is
larger than the limit and states the limit, the other (DETECT-11) says
the same of the decompressed content.

**DETECT-37.** Input that starts with the zstd magic (`28 B5 2F FD`) or
the xz magic (`FD 37 7A 58 5A 00`) is refused with a message that names
the compression and says to decompress it first.

**DETECT-38.** Replaces the name test of DETECT-20. Only the magic
decides: `PERFILE2`, `2ELIFREP`, and the version 1 magic `PERFFILE`. A
text export that happens to be named `perf.data` is read as text.

**DETECT-39.** Replaces the wording of DETECT-31. The message lists the
formats that can be read and says that a format can be named.

**DETECT-40.** The library's errors carry no path. The command line adds
it (DETECT-2).
