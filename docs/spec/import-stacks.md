# Import: folded stacks, macOS `sample`, Linux `perf script`

Three line-oriented text formats. `import-detect.md` says how an input
reaches one of them. Each decoder takes UTF-8 text and produces one
profile, or one error.

Rule ids are stable. Tests cite them as `STACKS-n` (shared), `FOLDED-n`,
`SAMPLE-n` and `PERF-n`.

## Summary

| | Folded stacks | macOS `sample` | Linux `perf script` |
| --- | --- | --- | --- |
| Profile source label | `Folded stacks` | `macOS sample` | `Linux perf` |
| Tracks | one, `All stacks` | one per thread header | one per (command, id, idle CPU, event) |
| Track kind | aggregate | aggregate | points |
| Track unit | count | samples | samples |
| Perf event on track | none | none | event name with modifiers |
| Record time | none | none | sample timestamp, ns |
| Record weight | the line's weight | exclusive sample count | always 1 |
| Symbol name | frame text | function name, or address for `???` | function name, or `0x` address for unknown |
| Symbol detail | empty | image, plus source location when present | image (DSO) |
| Clock origin | none (0) | none (0) | earliest sample timestamp |
| Marks, thread CPU deltas, intervals | never | never | never |
| Notes | none | one, always | one, when a period column is present |

## Model contract these decoders rely on

The model has its own spec. These are the properties the decoders depend
on. Limits marked "model" are enforced by the model, and the decoder
only has to pass the failure through.

| Property | Value |
| --- | --- |
| Symbol identity | the exact pair (name, detail). Equal pairs are one symbol. |
| Symbol name | must not be blank. name + detail at most 65,536 bytes (model). |
| Symbols per profile | at most 500,000 (model) |
| Total label text | at most 64 MiB over symbols, track names and perf events (model) |
| Call path | a root-first sequence of symbols. Equal sequences are one path. Recursion is kept: `f;f` is two levels. |
| Call path depth | at most 1,024 frames (model) |
| Call path nodes | at most 2,000,000 distinct (parent, symbol) pairs (model) |
| Tracks | at most 8,192. Name not blank, at most 65,536 bytes (model). |
| Records | at most 4,000,000 per profile. Weight is a positive 64-bit integer. Each record has a non-empty call path. (model) |
| Track total | the sum of weights must fit in 64 bits (model) |
| Aggregate track | records keep file order. A record's position is the sum of the weights before it. |
| Points track | records are sorted by time when the profile is finished. Equal times keep input order. |
| Clock origin | the earliest tick over all clocked tracks is subtracted from every record and kept as the profile's origin. |
| Empty tracks | a track without records is dropped. A profile without tracks is an error (model). |
| Notes | free text, at most 32 per profile, each at most 4,096 bytes. Extra notes are dropped silently. |
| Demangling | done by the model after all symbols are interned, on the symbol name only. Rust legacy and v0 manglings, printed without the hash. Two mangled names that print the same stay two symbols. |

The decoders pass names through unchanged. They do no demangling of
their own. `sample` and `perf script` normally print C++ and Swift names
already demangled.

## Shared rules

**STACKS-1.** Lines end at a line feed. A carriage return before it is
not part of the line. The last line needs no terminator.

**STACKS-2.** Line numbers in messages are 1-based and count every line
of the text the decoder received, including comments and blank lines.

**STACKS-3.** A *count* is one or more ASCII digits and nothing else. No
sign, no decimal point, no exponent, no separators. Leading zeros are
allowed. It must fit in an unsigned 64-bit integer. Where a rule says
*positive count*, zero is also rejected.

**STACKS-4.** Error messages never contain text from the input: no frame
names, commands, paths or line content. They carry a line number where
one exists. Tests pin this with 350,000-byte frame names, commands and
source paths in all three formats.

**STACKS-5.** One malformed line fails the whole import. No decoder
skips bad lines.

**STACKS-6.** Depth is bounded in all three formats at 1,024 frames per
call path. 1,024 frames import, 1,025 fail.

---

## Folded stacks

One line per call path with a weight, as written by the
`stackcollapse-*` scripts, `inferno-collapse-*`, `py-spy --format raw`
and many others.

```
# comment
main;f;f;函数  1
main;f;f;函数 3
worker loop	5
```

Result: one track `All stacks`, aggregate, count, total 9, three records
in file order. The first record's path is `main`, `f`, `f`, `函数`. The
last record's path is the single frame `worker loop`.

### Grammar

**FOLDED-1.** Each line is trimmed of whitespace on both sides. A line
that is then empty, or starts with `#`, is skipped.

**FOLDED-2.** Every other line is `STACK WS WEIGHT`. The split point is
the *last* whitespace character of the trimmed line. Any Unicode
whitespace separates, including a tab. More than one separator is fine:
the extra ones end up at the end of STACK and are trimmed with the last
frame.

**FOLDED-3.** WEIGHT is a positive count (STACKS-3). `0`, `-1`, `0.1`
and `18446744073709551616` are rejected.

**FOLDED-4.** STACK is split at every `;`. The frames run root first:
the leftmost frame is the outermost caller, the rightmost is the leaf.

**FOLDED-5.** Each frame is trimmed of whitespace on both sides. A frame
may contain inner spaces (`worker loop`). A frame that is empty after
trimming is rejected, so `a;;b 3`, `a; 3` and `;a 3` fail.

**FOLDED-6.** A line without `;` is a stack of one frame (`main 5`).

### Mapping

**FOLDED-7.** The profile has exactly one track. Name `All stacks`, kind
aggregate, unit count, no perf event. The unit is count because the
format says nothing about what the weight measures.

**FOLDED-8.** A frame becomes a symbol whose name is the frame text and
whose detail is empty. Suffix annotations such as `_[k]` or `_[j]` and
module prefixes such as `libc.so!malloc` stay in the name as written.

**FOLDED-9.** Each line becomes one record with the line's weight and
call path. Lines with the same stack are not merged. Records keep file
order.

**FOLDED-10.** The profile has no clock, no notes, no marks.

### Rejections

**FOLDED-11.** A line with no whitespace, or whose last field is not a
positive count, is rejected. The message names the line and says a
stack and a positive integer weight are needed. Old wording:
`folded line N needs a stack and positive integer weight`. Examples:
`a;b` (no weight), `a; b -1`, `a;b 0`, `a;b 0.1`.

**FOLDED-12.** An empty frame is rejected with the line number. Old
wording: `empty frame on folded line N`.

**FOLDED-13.** Input with no stack lines (empty, or only comments) is
rejected with the model's "no samples" error.

**FOLDED-14.** The sum of all weights must fit in 64 bits.
`a;b 18446744073709551615` followed by `c;d 1` is rejected (model: track
total overflow).

**FOLDED-15.** A stack of more than 1,024 frames is rejected (model
depth limit). A frame longer than 65,536 bytes is rejected (model symbol
limit).

---

## macOS `sample`

The text report of `/usr/bin/sample PID`, also produced by Activity
Monitor's "Sample Process". Only the `Call graph:` section is read.

### Format facts

The report starts with a header block, then the call graph, then
summary sections:

```
Analysis of sampling demo (pid 1) every 1 millisecond
Process: demo [1]

Call graph:
    9 Thread_23   DispatchQueue_1: main (serial)
    + 8 start  (in dyld) + 3  [0x1]
    + ! 6 foo  (in demo) + 1  [0x2]
    + ! : 3 foo  (in demo) + 2  [0x3]
    + ! : | 1 -[Obj do:  more:]  (in App Kit) + 7  (App.m:27)  [0x4]
    + ! 1 ???  (in <unknown binary>)  [0x5]
    5 Thread_42: ev-arena
      5 Thread_9_start  (in libpthread)
        5 semaphore_wait_trap  (in libkernel)

Total number in stack (recursive counted multiple, when >=5):
    999 start
Sort by top of stack, same collapsed (when >= 5):
Binary Images:
```

- Each call graph row is: indentation, a sample count, whitespace, a
  label.
- The indentation is made of spaces and the guide characters `+`, `!`,
  `:` and `|`. Which guide character appears varies with branching and
  carries no meaning. Only the column where the count starts matters.
- Each level of nesting moves the count two columns to the right.
- A row at the leftmost column is a thread. Its count is the number of
  samples taken of that thread.
- Counts are inclusive: a row's count covers the row and everything
  below it.
- A frame label is `NAME  (in IMAGE) + OFFSET  [ADDRESS]`, optionally
  with a source location. The location appears either in parentheses
  before the address, `(App.m:27)  [0x4]`, or bare after the address,
  `[0x4]  App.m:27`. An unsymbolicated frame has the name `???`.

### Recognition and section bounds

**SAMPLE-1.** Detection is DETECT-28: the text starts with
`Analysis of sampling `, or some line trims to exactly `Call graph:`.

**SAMPLE-2.** The call graph starts after the first line that, trimmed
on both sides, is exactly `Call graph:`. Everything before it is
ignored: process name, path, sampling interval, versions, dates. If
there is no such line the import fails. The message says the macOS
sample call graph is missing. Old wording:
`missing macOS sample call graph`.

**SAMPLE-3.** The call graph ends at the first later line that begins,
at column 0, with one of `Total number in stack`, `Sort by top of stack`
or `Binary Images:`, or at the end of the text. Everything after is
ignored.

**SAMPLE-4.** Inside the call graph, trailing whitespace is removed from
each line and lines that are then empty are skipped.

### Row grammar

**SAMPLE-5.** A row is `GUIDES COUNT WS LABEL`. GUIDES is the longest
leading run of the characters space, `+`, `|`, `:`, `!`. Tabs are not
guide characters. COUNT is a positive count (STACKS-3). LABEL is the rest
with leading whitespace removed, and it must not be empty. A row that
does not fit is rejected with its line number. Old wording:
`expected a count and frame on sample line N`. Examples: a row `2` with
no label, a row with count `0`.

**SAMPLE-6.** The *column* of a row is the length of GUIDES in bytes.
The column of the first row of the call graph is the margin. The depth
of a row is (column - margin) / 2.

**SAMPLE-7.** A row is rejected with its line number when its column is
left of the margin, when (column - margin) is odd, when its depth is
more than one deeper than the previous row's depth, or when its depth
exceeds 1,024. Old wording: `invalid sample stack depth on line N`.
Examples after a first row `    2 Thread_1`:

| Next row | Why it fails |
| --- | --- |
| `     2 main` | odd indent |
| `    + ! 2 main` | skips a level |
| `broken` | left of the margin |

**SAMPLE-8.** A label is a *thread header* when all of these hold:

- it starts with `Thread_` or `Thread ` (with a space),
- the id, which is the text after that prefix up to the first space or
  `:`, is a count or `0x` followed by hexadecimal digits,
- the label does not contain ` (in `.

| Label | Thread header? |
| --- | --- |
| `Thread_23   DispatchQueue_1: main (serial)` | yes |
| `Thread_42: ev-arena` | yes |
| `Thread_1` | yes |
| `Thread 0x1a2b` | yes |
| `Thread_` | no, empty id |
| `Thread_9_start  (in libpthread)` | no, a frame |
| `main` | no |

**SAMPLE-9.** A row at depth 0 must be a thread header. A row at any
other depth must not be one. Either violation is rejected with the line
number. Old wording: `invalid sample thread or indentation on line N`.
Examples: `    2 main` as the first row, `    2 Thread_` as the first
row, `    + 1 Thread_2` below a thread.

### Threads become tracks

**SAMPLE-10.** Every thread header row creates a new track. Kind
aggregate, unit samples, no perf event. The track name is the LABEL as
written, including its inner runs of spaces:
`Thread_23   DispatchQueue_1: main (serial)`.

**SAMPLE-11.** Tracks appear in file order. Two thread rows with the
same label make two tracks. Nothing is merged across threads.

### Counts become records

**SAMPLE-12.** Counts are inclusive. The weight recorded for a row is
its *exclusive* count: its own count minus the sum of the counts of its
direct children. A row with exclusive count 0 produces no record.

**SAMPLE-13.** If the direct children of a row sum to more than the
row's count, the import fails at the child that crosses the line. The
message gives the line number and says the children exceed their
parent's count. Old wording:
`children exceed their parent's count on sample line N`. Examples under
`    2 Thread_1`: children `1 foo` and `2 bar`; or `2 foo` with a child
`3 bar`.

**SAMPLE-14.** The call path of a frame row is the sequence of frame
symbols from depth 1 down to that row. The thread header is the track,
not a frame.

**SAMPLE-15.** A thread row with a positive exclusive count (samples of
the thread that have no frame at all) produces a record whose call path
is the single symbol `[no stack]` with empty detail.

**SAMPLE-16.** Records of a track are emitted when a row's subtree is
complete, so deeper rows come before their parents, and earlier
siblings before later ones. This order is the record order of the
aggregate track. Tests pin the set of records, not their order.

For the example in "Format facts" the result is two tracks.

Track 1, `Thread_23   DispatchQueue_1: main (serial)`, total 9:

| Call path | Weight |
| --- | --- |
| `start`, `foo`, `foo`, `-[Obj do:  more:]` | 1 |
| `start`, `foo`, `foo` | 2 |
| `start`, `foo` | 3 |
| `start`, `0x5` | 1 |
| `start` | 1 |
| `[no stack]` | 1 |

The two `foo` rows are the same symbol (same name and detail), so the
deepest path holds that symbol twice in a row. Recursion is kept.

Track 2, `Thread_42: ev-arena`, total 5: one record, path
`Thread_9_start`, `semaphore_wait_trap`, weight 5.

The line `999 start` after `Total number in stack` is not read.

### Frame labels become symbols

**SAMPLE-17.** A frame label without ` (in ` becomes a symbol with the
whole label as name and an empty detail.

**SAMPLE-18.** Otherwise the label is split at the *last* ` (in `. NAME
is the text before it, with trailing whitespace removed. IMAGE runs from
after ` (in ` to the matching `)`, where parentheses nested inside the
image are balanced and belong to it: `(in App (Beta))` has the image
`App (Beta)`. The TRAILER is everything after that `)`.

**SAMPLE-19.** If the TRAILER contains a bracketed ADDRESS (`[` ... `]`,
taking the last `[`), then:

- if NAME is exactly `???`, the symbol name becomes the ADDRESS text as
  written (`0x5`),
- the source location candidate is the text after `]` if that text
  contains a `:`, else the text before `[`.

Without brackets the whole TRAILER is the candidate.

**SAMPLE-20.** If the candidate contains a `:`, it is a source location.
It is trimmed, then leading characters out of `+`, `,`, digits and
whitespace are removed (this drops the `+ OFFSET` part). The symbol
detail is IMAGE, then the separator ` · ` (space, U+00B7 MIDDLE DOT,
space), then the location. Parentheses around the location are kept as
written.

**SAMPLE-21.** If the candidate has no `:`, the detail is IMAGE alone.
Offsets and instruction addresses are dropped on purpose, so all samples
of one function are one symbol. Source locations are kept, so different
lines of one function are different symbols.

| Label | Name | Detail |
| --- | --- | --- |
| `start  (in dyld) + 3  [0x1]` | `start` | `dyld` |
| `-[Obj do:  more:]  (in App Kit) + 7  (App.m:27)  [0x4]` | `-[Obj do:  more:]` | `App Kit · (App.m:27)` |
| `???  (in <unknown binary>)  [0x5]` | `0x5` | `<unknown binary>` |
| `visit  (in App (Beta)) + 40  (/src/My  App/View.mm:18)  [0x1]` | `visit` | `App (Beta) · (/src/My  App/View.mm:18)` |
| `visit  (in App (Beta)) + 26  (/src/My  App/View.mm:20)  [0x2]` | `visit` | `App (Beta) · (/src/My  App/View.mm:20)` |
| `visit  (in App) + 40  (/src/My  App/View.mm:18)  [0x3]` | `visit` | `App · (/src/My  App/View.mm:18)` |
| `visit  (in App (Beta))` | `visit` | `App (Beta)` |
| `Thread_9_start  (in libpthread)` | `Thread_9_start` | `libpthread` |
| `main  (in app) + 52  [0x100]  main.c:10` | `main` | `app · main.c:10` |

The last row follows from the rules and is not covered by an old test.
Source paths with double spaces survive unchanged, as rows 4 to 6 show.

**SAMPLE-22.** A label whose image parenthesis never closes is rejected.
Old wording: `unclosed sample image name`. A label whose IMAGE is blank,
as in `f  (in )`, or whose text after ` (in ` is longer than 131,072
bytes, is rejected. Old wording:
`empty or oversized sample image details`. Neither old message carried
a line number.

### Outcome

**SAMPLE-23.** A call graph section without any row is rejected. The
message says the call graph is empty and advises capturing while the
process is running. Old wording:
`empty macOS sample call graph. Capture while the process is running`.

**SAMPLE-24.** Every successful import adds this note:
`Samples include waiting threads. Each thread is counted independently.`
`sample` takes a sample of every thread at every tick whether or not
the thread is on a CPU, so counts are not CPU time and tracks must not
be added up as if they were.

**SAMPLE-25.** The profile has no clock and no marks. The sampling
interval from the header is not used, so weights stay sample counts and
are never converted to time.

**SAMPLE-26.** A thread header plus 1,024 nested frames imports. One
more level fails (SAMPLE-7).

---

## Linux `perf script`

The text printed by `perf script` for a `perf.data` capture.

### Format facts

The export command this tool documents and uses itself is:

```
perf script --ns -i perf.data -F comm,pid,tid,cpu,time,event,ip,sym,dso > perf.txt
```

With these fields, each sample prints as one header line followed by
the call chain, one frame per line, innermost frame first, then a blank
line:

```
pool  7 51/52 [003] 12345678.000000002: cycles:u:
            7ff1 worker::operator+(int)+0xfe (/bin/Test App (deleted))
            7ff2 run+0x5 (/bin/Test App)
            7ff3 run+0x2 (/bin/Test App)

```

- `comm` is the thread's command name. It can contain spaces and
  punctuation, and it is not quoted.
- `pid,tid` print as `PID/TID`. With only `tid` selected a bare number
  prints.
- `cpu` prints as a zero-padded number in square brackets.
- `time` is seconds on the perf clock with a fraction, followed by `:`.
  `--ns` gives 9 fractional digits, the default is 6.
- With the default field set (no `-F`), a `period` number prints between
  the time and the event.
- `event` is the event name including modifiers, followed by `:`. So
  `cycles:u` prints as `cycles:u:`.
- A frame line is the instruction pointer in hexadecimal, the symbol
  (with `+0xOFFSET` when `symoff` is selected or by default), and the
  DSO in parentheses. An unresolved symbol prints as `[unknown]`. A DSO
  path can contain spaces and can end with ` (deleted)`.
- A sample recorded without a call chain prints its single frame on the
  header line, after the event.
- Lines starting with `#` are comments (`perf script --header`).

### Line handling

**PERF-1.** Detection is DETECT-29: the first line that is neither blank
nor a comment is a valid sample header (PERF-4). The extensions `.perf`
and `.perf-script` force this decoder (DETECT-23). A test pins that the
example file of PERF-20 is detected as `perf script` and not as
`sample`, and that the example report of the macOS `sample` section is
detected as `sample` and not as `perf script`.

**PERF-2.** Every line is trimmed of whitespace on both sides before
anything else. Indentation carries no meaning.

**PERF-3.** Blank lines and lines starting with `#` are skipped between
samples. Inside a sample they end the call chain.

### Header grammar

**PERF-4.** A sample header is:

```
COMM ID [CPU] TIME: [PERIOD] EVENT: [FRAME]
```

It is read as follows.

1. TIME is the first whitespace-separated token of the line that fits
   PERF-5. A line without such a token is not a header.
2. The text before TIME is the thread part. If it ends with `]`, the
   text from its last `[` is the CPU: a count, spaces around the digits
   allowed. A `]` without a `[`, or brackets without a count, make the
   line not a header.
3. The last whitespace-separated token of what remains is ID. The text
   before it, with trailing whitespace removed, is COMM. COMM keeps its
   inner whitespace as written. A thread part with a single token is not
   a header.
4. ID is `TID` or `PID/TID`. Both numbers are counts.
5. After TIME: if the next token is a count, it is the PERIOD and EVENT
   is the token after it. Otherwise that token is EVENT.
6. EVENT must end with `:` and have at least one character before it.
   The final `:` is removed. Inner colons stay: `cycles:u:` is the event
   `cycles:u`.
7. Whatever follows EVENT on the line, if anything, is an inline FRAME
   (PERF-7).

| Header | COMM | ID | CPU | Time (ns) | Period | Event | Inline frame |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `pool  7 51/52 [003] 12345678.000000002: 10010 cycles:u:` | `pool  7` | `51/52` | 3 | 12345678000000002 | yes | `cycles:u` | no |
| `pool  7 51/53 12345678.5: cycles:u:` | `pool  7` | `51/53` | none | 12345678500000000 | no | `cycles:u` | no |
| `pool  7 51/52 [001] 12345679.000000: instructions: 7ff5 run (/bin/Test App)` | `pool  7` | `51/52` | 1 | 12345679000000000 | no | `instructions` | yes |
| `swapper 0 [000] 0.000: cpu-clock: 1 wait ([kernel.kallsyms])` | `swapper` | `0` | 0 | 0 | no | `cpu-clock` | yes |
| `[worker] 7/7 [000] 1.100: cpu-clock:u: 10 run (worker)` | `[worker]` | `7/7` | 0 | 1100000000 | no | `cpu-clock:u` | yes |

In rows 4 and 5 the number after the event is the instruction pointer of
the inline frame, not a period. A period can only stand before the
event.

**PERF-5.** TIME is `SECONDS.FRACTION:`. SECONDS is a count. FRACTION is
1 to 9 ASCII digits. The value in nanoseconds is SECONDS x 10^9 plus
FRACTION padded on the right with zeros to 9 digits. It must fit in 64
bits. The timestamp is converted with integer arithmetic only.

| Token | Result |
| --- | --- |
| `12345678.000000002:` | 12,345,678,000,000,002 ns |
| `12345678.5:` | 12,345,678,500,000,000 ns |
| `0.000:` | 0 ns |
| `0.0000000001:` | not a time (10 digits) |
| `18446744074.1:` | not a time (overflow) |
| `2:` | not a time (no fraction) |

**PERF-6.** COMM, ID and EVENT together must not exceed 131,072 bytes.
A longer line is not a header.

### Call chain

**PERF-7.** A frame is `PC SYMBOL (IMAGE)`:

- PC is the first token: an optional `0x`, then 1 to 16 hexadecimal
  digits.
- The line must end with `)`. IMAGE is the text inside the last pair of
  parentheses, found by matching that final `)` backwards with nested
  parentheses balanced. `(/bin/Test App (deleted))` gives the image
  `/bin/Test App (deleted)`. IMAGE must not be blank.
- SYMBOL is the text between PC and the opening parenthesis. At least
  one whitespace character must separate it from the parenthesis. It
  must not be empty. It may itself contain parentheses, spaces and
  operators: `worker::operator+(int)+0xfe`.

| Frame line | PC | Symbol text | Image |
| --- | --- | --- | --- |
| `7ff1 worker::operator+(int)+0xfe (/bin/Test App (deleted))` | `7ff1` | `worker::operator+(int)+0xfe` | `/bin/Test App (deleted)` |
| `ffff [unknown] ([kernel.kallsyms])` | `ffff` | `[unknown]` | `[kernel.kallsyms]` |
| `7ff4 run (inlined)` | `7ff4` | `run` | `inlined` |
| `11 foo ()` | rejected: blank image | | |
| `invalid stack row` | rejected: PC is not hexadecimal | | |
| `7ff1 (/lib/x.so)` | rejected: no symbol | | |
| `7ff1 run` | rejected: no image | | |

Row 3 is pinned by a test and is surprising: perf marks an inlined
frame with `(inlined)` where the DSO would be, and the decoder takes
the word `inlined` as the image.

**PERF-8.** The call chain of a sample is the inline frame, if present,
followed by every following line up to the first line that is blank, is
a comment, or is itself a valid header. Each of those lines must be a
frame (PERF-7).

**PERF-9.** perf prints the innermost frame first. The call path given
to the model is the reverse: outermost caller first, sampled leaf last.
The inline frame, when present, is the leaf.

**PERF-10.** A sample with no frame at all is rejected (PERF-22). Frame
lines that are not directly attached to a header, for example after a
blank line, are rejected too, because a line there must be a header.

**PERF-11.** A call chain may have at most 1,024 frames, the inline
frame included. The line holding frame 1,025 is rejected with its line
number. Old wording: `perf stack too deep on line N`.

### Frames become symbols

**PERF-12.** If the symbol text ends with `+0x` followed by one or more
hexadecimal digits, that offset is removed, together with whitespace
before it. `run+0x5` and `run+0x2` are both `run`. Only the last `+0x`
is considered, so `worker::operator+(int)+0xfe` becomes
`worker::operator+(int)`.

**PERF-13.** If the symbol text (after PERF-12) is exactly `[unknown]`,
`??` or `???`, the symbol name is `0x` followed by the PC digits as
written in the file. Example: `ffff [unknown] ([kernel.kallsyms])` has
the name `0xffff`.

**PERF-14.** Otherwise the symbol name is the symbol text. In every case
the symbol detail is IMAGE as written, full path included. The PC is not
kept for named symbols.

### Samples become records, threads become tracks

**PERF-15.** Each sample becomes one point record: time is the header
timestamp in nanoseconds, weight is 1, call path per PERF-9.

**PERF-16.** The PERIOD is read and discarded. Every sample weighs 1
whatever its period. If at least one header in the file had a period,
the profile gets the note
`Each perf observation counts once. Event periods are ignored.` Without
any period there is no note.

**PERF-17.** A track is identified by the four values (COMM, ID, idle
CPU, EVENT), compared as text. ID is compared as written, so `52` and
`51/52` are different tracks. The idle CPU is defined in PERF-19 and is
absent for normal threads. Each distinct identity gets one track, in the
order of first appearance in the file. One thread sampled under the
events `cpu-clock:u`, `cpu-clock`, `cpu-clock:k` and `cycles:u` gives
four tracks, even when all four samples share a timestamp.

**PERF-18.** Tracks are kind points, unit samples. The track's perf
event is EVENT, with modifiers (`cycles:u`, not `cycles`). The model
uses it to refuse comparisons across different events. The track name
is

```
COMM ID  EVENT
```

with one space between COMM and ID and two spaces before EVENT, for
example `pool  7 51/52  cycles:u`.

**PERF-19.** The kernel's idle threads all have TID 0, one per CPU. When
TID is 0 and the header has a CPU, that CPU is part of the track
identity and the name is `COMM ID [CPU n]  EVENT` with the CPU number in
plain decimal, for example `swapper 0 [CPU 1]  cpu-clock`. For any other
TID the CPU is validated and then ignored, because normal threads
migrate. When TID is 0 and no CPU is printed, all idle samples share one
track.

**PERF-20.** Within a track, records are ordered by time. Records with
equal time keep file order and are all kept. The earliest timestamp over
all tracks becomes the profile's clock origin and is subtracted from
every record.

Example (the file a test pins):

```
# perf script --header
#
pool  7 51/52 [003] 12345678.000000002: 10010 cycles:u:
    7ff1 worker::operator+(int)+0xfe (/bin/Test App (deleted))
    7ff2 run+0x5 (/bin/Test App)
    7ff3 run+0x2 (/bin/Test App)

pool  7 51/52 [002] 12345678.000000001: 20202 cycles:u:
    ffff [unknown] ([kernel.kallsyms])
pool  7 51/53 12345678.5: cycles:u:
    7ff4 run (inlined)
pool  7 51/52 [001] 12345679.000000: instructions: 7ff5 run (/bin/Test App)
```

| Track | Name | Records (time after origin, call path) |
| --- | --- | --- |
| 1 | `pool  7 51/52  cycles:u` | 0: `0xffff`. 1: `run`, `run`, `worker::operator+(int)` |
| 2 | `pool  7 51/53  cycles:u` | 499,999,999: `run` (detail `inlined`) |
| 3 | `pool  7 51/52  instructions` | 999,999,999: `run` (detail `/bin/Test App`) |

The origin is 12,345,678,000,000,001 ns. In track 1 the second sample of
the file sorts first. The two `run` frames are one symbol, so the path
holds it twice. `worker::operator+(int)` has the detail
`/bin/Test App (deleted)`. A header may follow a frame line directly,
without a blank line. The note about periods is present.

Second example:

```
swapper 0 [000] 0.000: cpu-clock: 1 wait ([kernel.kallsyms])
swapper 0 [001] 0.000: cpu-clock: 2 wait ([kernel.kallsyms])
task 44 0.000: cpu-clock: 3 a (lib)
task 44 0.000: cpu-clock: 4 b (lib)
```

Three tracks: `swapper 0 [CPU 0]  cpu-clock`,
`swapper 0 [CPU 1]  cpu-clock`, and `task 44  cpu-clock` with two
records at time 0 in file order. No note.

### Rejections

**PERF-21.** Input with no sample (empty, or only comments and blank
lines) is rejected. The message says there are no perf samples and
contains the export command. Old wording:
`no perf samples. Export with <command>`.

**PERF-22.** Every structural failure uses one message. It names the
line, says a timestamped perf event with IP, symbol and image was
expected, and contains the export command. Old wording:
`expected a timestamped perf event and IP, symbol, image on line N. Export with <command>`.
The line is the header's line when the header is bad or has no frames,
and the frame's line when a frame is bad. Cases pinned by tests:

| Input | Failing line | Reason |
| --- | --- | --- |
| `task 1 cycles:` / `1 a (lib)` | 1 | no timestamp |
| `task 1 0.000: cycles:` | 1 | no frames |
| `task 1 18446744074.1: cycles:` / `1 a (lib)` | 1 | timestamp overflow |
| `task 1 0.0000000001: cycles:` / `1 a (lib)` | 1 | 10 fractional digits |
| `task 1 2.0: cycles:` / `invalid stack row` | 2 | not a frame |
| `task 1 2.0: cycles:` / `11 foo ()` | 2 | blank image |
| `task 1 2.0: cycles:` / `1 a (lib)` / blank / `2 b (lib)` | 4 | frame without header |
| `task 1 2.0: cycles:` / `1 a (lib)` / `task 1 3.0: cycles:` | 3 | header without frames |
| `task 1 2.0: sched:sched_switch: prev_comm=task` | 1 | tracepoint payload is not a frame |
| `worker 7/7 1.100: cpu-clock:u:` / `not a stack` | 2 | not a frame |

The tracepoint row is pinned by a test: an event that prints a payload
instead of a call chain is refused, not skipped, and it fails the whole
file.

**PERF-23.** Messages follow STACKS-4. A test checks that the command
name from the input (`task`) is absent from every message above.

### The export command

**PERF-24.** The command text in messages is exactly

```
perf script --ns -i perf.data -F comm,pid,tid,cpu,time,event,ip,sym,dso > perf.txt
```

**PERF-25.** The grammar accepts more than that command produces: the
ID without PID, a missing CPU, 1 to 9 fractional digits, a period
column, and inline frames. This lets the default `perf script` output
load too, as long as every sample has symbol and DSO.

**PERF-26.** The recorder's own `perf script` invocation must use the
same arguments as the command in PERF-24, in the same order. A test
compares the two strings, so advice and practice cannot drift apart.

---

## Limits

| What | Limit | Source |
| --- | --- | --- |
| Input bytes | 268,435,456 | detection |
| Frames per call path | 1,024 | STACKS-6, model |
| `sample`: text after ` (in ` in one label | 131,072 bytes | SAMPLE-22 |
| `perf`: COMM + ID + EVENT | 131,072 bytes | PERF-6 |
| `perf`: PC | 16 hex digits | PERF-7 |
| Symbol name + detail | 65,536 bytes | model |
| Track name | 65,536 bytes | model |
| Tracks | 8,192 | model |
| Symbols | 500,000 | model |
| Call path nodes | 2,000,000 | model |
| Records | 4,000,000 | model |
| Label text in total | 64 MiB | model |

## Weaknesses and open questions

### Folded stacks

1. **Two-column files are misread, silently.** Differential folded
   output (`difffolded.pl`, `inferno-diff-folded`) has `stack N1 N2`.
   The decoder takes N2 as the weight and makes `leaf N1` the last
   frame's name. The same happens to any stack line with a trailing
   numeric field.
2. **`#` comments collide with frames.** A stack whose first frame
   starts with `#` is dropped without a message. Most collapse tools
   write no comments at all.
3. **Fractional weights are rejected.** Some tools write seconds or
   averaged counts as decimals. Zero weights fail the import instead of
   being skipped.
4. **The unit is always count.** There is no way to say that the
   weights are samples, microseconds or bytes, so such a profile cannot
   be compared with one that carries a unit. A user-supplied unit would
   fix it.
5. **No thread or process split.** Conventions such as a first frame
   `comm-pid/tid` or `process;thread;...` are kept as ordinary frames.
6. **Each line is a record.** Unmerged input with millions of repeated
   stacks hits the 4,000,000 record limit although it has few distinct
   paths. Merging equal paths would lift that, at the cost of file
   order, which has no meaning in this format anyway.
7. **Overflow has no line number.** FOLDED-14 fails with the model's
   message and does not say which line crossed the limit.
8. **Any Unicode whitespace separates**, including no-break space. That
   looks accidental. Space and tab are what tools write.

### macOS `sample`

1. **Thread header detection is heuristic.** A thread whose name
   contains ` (in ` is not a header, and the file fails. A frame at
   depth 1 or deeper whose label looks like `Thread_12` with no image
   fails too.
2. **Source file names lose leading digits.** In the layout with the
   location after the address, SAMPLE-20 strips leading digits, so
   `[0x1]  2d_render.c:10` becomes `d_render.c:10`. The stripping is
   only needed for the `+ OFFSET` in the other layout.
3. **Two spellings of one location.** The location keeps its
   parentheses in one layout and has none in the other, so the same
   site gets two different details across `sample` versions, and
   comparisons across them will not match.
4. **The last ` (in ` wins.** A source path or image that contains
   ` (in ` breaks the split.
5. **`???` frames are named by address.** Every distinct address is a
   distinct symbol and, with address space randomization, never matches
   a second recording. Image plus offset would be stable.
6. **Exclusive counts assume a complete tree.** If the report was
   pruned (`filtercalltree`, or `sample` options that drop small
   branches), the missing children's samples are charged to the parent
   as self time.
7. **The header is discarded.** The sampling interval would allow an
   approximate time unit. Process name, PID and date would label the
   profile. None is kept.
8. **Thread names keep their padding** (`Thread_23   DispatchQueue_1:
   ...`) and the unstable thread number, so matching a thread across
   two recordings by name is not possible.
9. **Duplicate thread labels** produce tracks with identical names.
10. **Strictness.** Tabs in the indentation, an indent step other than
    two, or one damaged row fail the whole file. SAMPLE-22 messages
    have no line number.
11. **Only the call graph is read.** `spindump` and "heavy" formatted
    reports are different formats and are not recognized.

### Linux `perf script`

1. **Any non-sample line fails the file.** Tracepoint events with a
   payload, `--show-mmap-events`, `--show-switch-events`, `-F +srcline`
   (an extra line per frame), `-F +brstack` and similar all fail. A
   capture that mixes `cycles` with scheduler tracepoints cannot be
   imported at all. Skipping unsupported events with a note that counts
   them would be more useful.
2. **Periods are dropped.** Every sample weighs 1. With frequency
   sampling this is a fair approximation. With fixed-period events, or
   events such as `cache-misses`, weight by period is the measurement.
   The note says so only when a period column is present, which the
   documented export command never prints. Open question: add `period`
   to the export fields and carry it as a second measure.
3. **Finding the timestamp by scanning.** The first token that looks
   like `digits.digits:` is taken as the time. A command name that
   contains such a token is misparsed.
4. **Tracks are keyed by text.** A thread that renames itself (`exec`,
   `prctl`) splits into several tracks. `7` and `7/7` are different
   tracks. A program with many short-lived threads hits the 8,192 track
   limit, and the model's message for that ("too many tracks or invalid
   track name") does not explain it.
5. **Unknown symbols are named by raw address** and never match across
   runs. DSO plus offset would.
6. **`(inlined)` becomes the image.** An inlined `run` and a real `run`
   are two symbols with different details, which splits a function's
   cost and breaks comparisons. The enclosing frame's DSO is the honest
   answer.
7. **Frames must have symbol and DSO.** Output of `-F ip,sym` (no DSO)
   or `-F ip` fails with the generic message.
8. **An inline frame followed by frame lines** is accepted, with the
   inline frame as the leaf. Real perf output does not seem to produce
   this. The behavior looks accidental.
9. **No process grouping.** PID is validated and then only used as part
   of the ID text. Tracks are a flat list.
10. **Depth error lacks the export hint**, unlike the other messages,
    and is the only one a real capture can hit with `--call-graph dwarf`
    and deep recursion.
11. **The whole text is held in memory** under the 256 MiB cap. See
    `import-detect.md`.
12. **Demangling depends on perf.** With `--no-demangle`, C++ names stay
    mangled, because the model only handles Rust.

## Changes in the rewrite

The rules above record the old behavior. The new decoders keep them
except where a rule below says otherwise. These rules win.

**STACKS-7.** A symbol has a name, a module and a source file instead of
a name and a free-form detail (`model.md`, SYM-1 to SYM-3):

| Format | Module | File |
| --- | --- | --- |
| Folded stacks | empty | empty |
| macOS `sample` | IMAGE | the source file of the location, if any |
| `perf script` | PERF-27 | empty |

**STACKS-8.** Each decoder demangles symbol names before they are
interned (SYM-5), so two mangled names that print the same are one
symbol.

**STACKS-9.** When the model refuses something while a line is being
read (a limit, an overflowing total), the error carries that line's
number. This answers folded weakness 7.

**STACKS-10.** The profile's format names are `folded`, `sample` and
`perf-script`. A caller uses the same names to force a decoder
(DETECT-33).

**SAMPLE-27.** Replaces the detail of SAMPLE-20 and SAMPLE-21. The
location is reduced to its source file: an offset prefix (`+`, digits
and commas) is removed only when the candidate starts with `+`,
surrounding parentheses are removed, and a trailing `:LINE` is removed.
The line is where the sample was taken, not where the function is
defined, so it is not part of the symbol: all samples of one function
are one symbol. A file name that starts with a digit keeps it
(`2d_render.c`). Both layouts of the location give the same file.

**SAMPLE-28.** A thread header's id becomes the track's thread id when
it is a number that fits 64 bits.

**SAMPLE-29.** The messages of SAMPLE-22 carry the line number, and a
blank image and an oversized one have separate messages.

**PERF-27.** Replaces the detail of PERF-14. The module is the last path
component of IMAGE, without a trailing ` (deleted)`. A bracketed name
such as `[kernel.kallsyms]` is kept as written.

**PERF-28.** Replaces the surprise of PERF-7 row 3. `(inlined)` is not
an image. An inlined frame takes the module of the nearest caller frame
in the same call chain that has an image, or an empty module when there
is none.

**PERF-29.** A track records the PID and TID of its header.

**PERF-30.** The depth message of PERF-11 states the limit and the line.

Still open from the weaknesses above: weighting samples by period,
skipping events that carry a payload instead of a call chain, and
merging equal folded stacks.
