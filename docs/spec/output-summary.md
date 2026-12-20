# Text summary of a stack profile

This spec describes the plain-text summary the old tool prints for one
stack profile and one selection. It is the human form. The JSON form is
proposed at the end, outside the rules.

Related specs: `presentation.md` (the Presentation section embedded
here), `output-report.md` (the Markdown report of the same selection),
`compare.md` (two recordings).

## Scope

In scope: every line the summary prints, in order, with formatting,
limits and edge cases; how the track and range of the selection are
chosen and stated; what goes to standard output.

Out of scope: how recordings are decoded, how the model is built, how
weights are aggregated. Those belong to the model and analysis specs.
This spec names what it needs from them in the next section.

## What the summary needs from the model and analysis

| Name used here | Meaning | Owner |
| --- | --- | --- |
| source label | A fixed label for the input format, not the file name. Old values: `Instruments`, `macOS sample`, `Folded stacks`, `Linux perf`, `speedscope`, `Firefox / Samply`, `Chrome CPU`, `Chrome Trace`. | import |
| track list | Tracks in model order. Each has a name, a kind, a unit, a whole-track weight total, a record count and a mark count. | model |
| track kind | `points` (weighted samples at an instant), `intervals` (exclusive spans), `aggregate` (weights with no clock). | model |
| track unit | `time`, `bytes`, `samples`, `count`. | model |
| symbol count | Number of distinct symbols (name plus detail) in the whole profile, including symbols used only by marks and symbols outside the selection. | model |
| clock origin | The input clock tick, in nanoseconds, that was subtracted from every timed record. A signed integer wider than 64 bits. It can be negative. | model |
| recording length | Length of the shared recording clock in nanoseconds, from the origin to one tick past the last timed record or mark on any timed track. | model |
| first and last sample time | For a points track with at least one record: the time of its first and last record on the recording clock. | model |
| domain of a track | `[0, recording length)` for a timed track. `[0, whole-track total)` for an aggregate track. | model |
| selection | One track and one half-open range `[start, end)` on that track's domain. | analysis |
| selection records | Number of records of the track that contribute to the range. A point contributes when `start <= at < end`. An interval contributes when it overlaps the range. | analysis |
| selection marks | Number of marks with `start <= at < end`. | analysis |
| selection weight | Sum of contributed weight. A point contributes its full weight. An interval contributes only its overlap with the range. | analysis |
| self weight of a function | Weight of the selection whose leaf frame is this function. | analysis |
| total weight of a function | Weight of the selection whose stack contains this function, counted once per record even under recursion. | analysis |
| hot list | Functions with self weight above zero, ordered by self weight descending, then total weight descending, then model order ascending (the order in which the importer first saw the symbol). | analysis |
| notes | Up to 32 free-text notes the importer attached to the profile, in order. | import |
| draws | The rows of a toolkit draw trace, empty for other recordings. See `presentation.md`. | frames |

## Rules

### Routing

**SUMMARY-1.** The summary is written to standard output, with no extra
text before or after it. It ends with a newline. Nothing is written to
standard error on success.

**SUMMARY-2.** The summary is produced when the user asks for it (old
flag `--summary`). On a platform without a viewer (anything but macOS in
the old tool) it is also produced when no output mode is given, in place
of opening a window.

**SUMMARY-3.** A summary request combined with a baseline recording (old
flag `--compare`) and no report directory fails with
`compare stack profiles with --report DIR --compare BEFORE`. Nothing is
printed.

**SUMMARY-4.** A summary request combined with the time-view switch (old
flag `--timeline`) fails. The old tool has two messages for this:
`--summary cannot show a stack chart` when the summary was asked for
explicitly, and `--timeline requires a viewer or benchmark` when the
summary is the fallback of SUMMARY-2.

### Choosing the track

**SUMMARY-5.** Track numbers shown to and accepted from the user are
1-based and follow model order. Internally the first track is index 0.

**SUMMARY-6.** With one explicit track number, that track is selected.
A number outside `1..=N` (N is the track count) fails with
`--track must be in 1..=N`.

**SUMMARY-7.** With an explicit list of two or more track numbers, the
analysis spec builds one temporary combined track and appends it after
the existing tracks. The combined track is selected. It then appears in
the summary like any other track: it is counted in the header, listed
last with the next free number, and named `Combined tracks ` followed by
the member numbers in the order given, joined by commas (example
`Combined tracks 2,1`). When the members carry a perf event the name
ends with ` · ` and the event (the separator is U+00B7 with one space on
each side), for example `Combined tracks 1,2 · cycles:u`. The rules for
which lists are valid belong to the analysis spec.

**SUMMARY-8.** With no explicit track, the default track is the one with
the most records. Ties go to the track with the most marks. Remaining
ties go to the lowest track number.

**SUMMARY-9.** When the request names a time range or the time view, the
default track of SUMMARY-8 is chosen among timed tracks only (aggregate
tracks are skipped). If the profile has no timed track, track 1 is
chosen, and the range then fails by SUMMARY-12.

### Choosing the range

**SUMMARY-10.** With no explicit range, the range is the whole domain of
the selected track.

**SUMMARY-11.** An explicit range is given in decimal milliseconds on
the recording clock (old flag `--range-ms START..END`, at most six
fractional digits, converted to integer nanoseconds without floating
point). Zero is the clock origin, which is the first timestamp across
all tracks. The start is used as given. The end is clipped to the
recording length. If the clipped range is empty the request fails with
`--range-ms is outside the recording`.

**SUMMARY-12.** An explicit range on an aggregate track fails with
`--range-ms requires timestamps. This track has only aggregate weights.`

### Layout

**SUMMARY-13.** The summary has these parts in this order. Parts marked
optional are omitted entirely, including their leading blank line, when
their condition is false.

| # | Part | Condition |
| --- | --- | --- |
| 1 | Header line | always |
| 2 | One line per track | always |
| 3 | Blank line, clock line, selection line | selected track is timed |
| 4 | Sample-weight line | selected track is points with unit time |
| 5 | Blank line, bottom-up heading, column header, function rows | hot list is not empty |
| 6 | Blank line, Presentation section | profile has draws |
| 7 | One line per note | profile has notes |

There is no blank line between part 5 (or 6) and part 7.

### Header and track list

**SUMMARY-14.** The header line is
`{source label}  |  {N} tracks  |  {M} symbols`. The separators are two
spaces, a vertical bar, two spaces. N is the track count, including a
combined track if one was added. M is the symbol count of the whole
profile. The words `tracks` and `symbols` are never singular:
a one-track profile prints `1 tracks`.

**SUMMARY-15.** Each track prints one line:

```
{marker} {number}   {name}   {records} {kind word}   {marks} marks   {total} {unit word}
```

- `{marker}` is `>` for the selected track and a space for the others.
- `{number}` is the 1-based track number, right-aligned in a field of 3.
  A number with more than 3 digits widens the field.
- Fields are separated by exactly three spaces.
- `{records}` and `{marks}` are whole-track counts. `{total}` is the
  whole-track weight. None of them depend on the selected range.
- The kind and unit words come from the tables in SUMMARY-16.
- Words are never singular: `1 observations`, `1 marks`.

**SUMMARY-16.** Kind and unit words:

| Kind | Word | | Unit | Word |
| --- | --- | --- | --- | --- |
| points | `observations` | | time | `ns` |
| intervals | `intervals` | | bytes | `bytes` |
| aggregate | `stacks` | | samples | `samples` |
| | | | count | `count` |

**SUMMARY-17.** A points track with at least one record appends
`   sample times [{first}..{last + 1}) ns` to its line (three leading
spaces). `{first}` and `{last}` are the times of its first and last
record on the recording clock, in nanoseconds. The upper bound is one
nanosecond past the last sample because a sample occupies one tick,
whatever its weight. The bounds ignore marks. The suffix is printed for
every unit, not only time. It is not printed for intervals tracks, for
aggregate tracks, or for a points track that holds only marks.

**SUMMARY-18.** All numbers in the summary are decimal integers with no
thousands separators, except the percent column (SUMMARY-25) and the
numbers inside the Presentation section.

**SUMMARY-19.** In track names, function names, function details and
notes, every Unicode control character (general category Cc, which
includes tab, newline, carriage return and escape) is replaced by one
space. No other character is changed. The source label is printed as is.

### Selection lines

**SUMMARY-20.** For a timed selected track, after one blank line, the
clock line is
`Clock origin   {origin} ns    Recording   {length} ns`.
There are three spaces after `Clock origin`, four spaces between `ns`
and `Recording`, and three spaces after `Recording`. `{origin}` is the
clock origin and can carry a leading `-`. `{length}` is the recording
length.

**SUMMARY-21.** The selection line follows:

```
Track {number}   [{start}..{end}) ns   {kind word} {records}   marks {marks}   weight {weight} {unit word}
```

`{start}` and `{end}` are the range in nanoseconds on the recording
clock. `{records}`, `{marks}` and `{weight}` are the selection records,
selection marks and selection weight. Note the word order differs from
the track list: here the word comes before the count. The range unit is
always `ns`. The weight unit is the track's unit word.

**SUMMARY-22.** For an aggregate selected track, neither the clock line
nor the selection line is printed. The selection is then stated only by
the `>` marker and by the heading of SUMMARY-24.

**SUMMARY-23.** When the selected track is points with unit time, the
line `Time is statistical sample weight.` follows the selection line. It
is printed even when the selection is empty.

### Bottom-up table

**SUMMARY-24.** When the hot list is not empty, after one blank line,
the heading is `Track {number}  |  Bottom-up ({unit word})` and the
column header is

```
          Self           Total   Self %  Function
```

That is `Self` right-aligned in 14, two spaces, `Total` right-aligned in
14, two spaces, `Self %` right-aligned in 7, two spaces, `Function`.

**SUMMARY-25.** One row per function follows, for the first 20 entries
of the hot list. Functions beyond 20 are dropped without any marker.
A row is

```
{self:>14}  {total:>14}  {percent:>6}%  {name}  {detail}
```

- `{self}` and `{total}` are the function's self and total weight,
  right-aligned in 14. A value with more than 14 digits widens the
  column for that row only.
- `{percent}` is `self * (100 / max(selection weight, 1))`, computed in
  64-bit floating point (the division first, then the multiplication),
  printed with exactly two decimals, right-aligned in 6. The percent
  base is the selection weight, not the whole-track total.
- `{name}` and `{detail}` are separated by two spaces. When the detail
  is empty the row still ends with those two spaces, so the line has
  trailing whitespace. This is surprising but it is what the old tool
  prints.

**SUMMARY-26.** Two-decimal rounding follows the standard formatter of
the old implementation language: the exact binary value is rounded to
the nearest two-decimal number. The old tests do not pin the tie case.
The percents of a table can sum to more or less than 100.00 (see the
worked example: 42.86 + 42.86 + 14.29 = 100.01).

**SUMMARY-27.** When the hot list is empty (an empty selection, or a
track with only marks), the blank line, heading, header and rows are all
omitted. No line says that the selection is empty. The selection line of
SUMMARY-21 then shows `weight 0`.

### Presentation, notes, and what is absent

**SUMMARY-28.** When the profile has draws, a blank line and the
Presentation section of `presentation.md` follow. The section always
covers the whole recording. It ignores the selected track and range.

**SUMMARY-29.** Each note prints one line `Note   {text}` (three spaces),
in importer order, with SUMMARY-19 applied. Notes come last, directly
after the previous part with no blank line.

**SUMMARY-30.** The summary prints nothing about thread CPU time. The
old model carries per-thread CPU deltas for Firefox and Samply profiles
(per-record deltas, a raw total, an attributed total and a count of
missing values), but no text output reads them. Their only visible
traces are the import note
`Skipped thread CPU deltas without nanosecond or microsecond units.` and
the rejection of such tracks from track lists.

**SUMMARY-31.** The summary has no dedicated line for the perf event of
a track. The event is visible only because the Linux perf importer puts
it at the end of the track name (for example `worker 7/7  cpu-clock:u`,
with two spaces before the event) and because the combined-track name
repeats it (SUMMARY-7). A perf track prints the unit word `samples`.

**SUMMARY-32.** The summary prints no call tree, no inverted tree, no
caller paths and no function list in any order but the hot list. Those
exist only in the old interactive viewer.

## Worked example

A profile with source label `example`. The input clock started at tick
1000, so the clock origin is 1000 ns. Four symbols exist: `main` with
detail `app`, `parse` with detail `app · parse.rs:10`, `render` with an
empty detail, and `frame` with an empty detail (used only by a mark).

| Track | Name | Kind, unit | Content (times already relative to the origin) |
| --- | --- | --- | --- |
| 1 | `main` | points, time | samples: at 0 weight 1000 stack `main > parse`; at 10 weight 2000 stack `main > render`; at 20 weight 1000 stack `main > render`; at 30 weight 3000 stack `main`; at 40 weight 500 stack `main > parse`. One mark `frame` at 15. |
| 2 | `wall` | intervals, time | one span `[5, 25)` with stack `main > render` |
| 3 | `heap` | aggregate, bytes | one weight 4096 with stack `main > parse` |

The recording length is 41 ns (one tick past the sample at 40). The
user selects track 1 and the range 0 ms to 0.00004 ms, which is
`[0..40)` ns.

The selection holds the samples at 0, 10, 20 and 30 (the one at 40 is
outside), one mark, and weight 7000. Self weights: `render` 3000,
`main` 3000, `parse` 1000. Total weights: `main` 7000, `render` 3000,
`parse` 1000. `main` and `render` tie on self weight, so the larger
total puts `main` first.

The importer attached one note.

Exact output:

```
example  |  3 tracks  |  4 symbols
>   1   main   5 observations   1 marks   7500 ns   sample times [0..41) ns
    2   wall   1 intervals   0 marks   20 ns
    3   heap   1 stacks   0 marks   4096 bytes

Clock origin   1000 ns    Recording   41 ns
Track 1   [0..40) ns   observations 4   marks 1   weight 7000 ns
Time is statistical sample weight.

Track 1  |  Bottom-up (ns)
          Self           Total   Self %  Function
          3000            7000   42.86%  main  app
          3000            3000   42.86%  render  
          1000            1000   14.29%  parse  app · parse.rs:10
Note   Time Profiler assigns a statistical weight to each point sample.
```

The `render` row ends with two spaces after the name.

The same profile with track 3 selected and no range prints no clock
line, no selection line and no sample-weight line:

```
example  |  3 tracks  |  4 symbols
    1   main   5 observations   1 marks   7500 ns   sample times [0..41) ns
    2   wall   1 intervals   0 marks   20 ns
>   3   heap   1 stacks   0 marks   4096 bytes

Track 3  |  Bottom-up (bytes)
          Self           Total   Self %  Function
          4096            4096  100.00%  parse  app · parse.rs:10
Note   Time Profiler assigns a statistical weight to each point sample.
```

## Examples pinned by the old tests

**Clipped intervals and empty selections** (test
`ranges_use_one_clock_and_never_infer_a_timestamp_from_a_weight`). One
profile whose input ticks start at 100. Track 1 `cpu` is points, time,
with one sample at tick 112 of weight 92. Track 2 `wall` is intervals,
time, with a span over ticks 100 to 110 and marks at ticks 110 and 120.
Track 3 is aggregate, time, with one weight 100000. The origin is 100
and the recording length is 21.

| Selection | The selection line contains |
| --- | --- |
| track 1, `[5..12)` | `[5..12) ns   observations 0   marks 0   weight 0 ns` |
| track 2, `[5..12)` | `[5..12) ns   intervals 1   marks 1   weight 5 ns` |
| track 1, `[12..13)` | `[12..13) ns   observations 1   marks 0   weight 92 ns` |

The interval `[0, 10)` contributes only its 5 ns overlap with `[5, 12)`.
The sample at 12 contributes its full weight 92 to a 1 ns range: a
weight is never turned into a duration. In the same profile a requested
range `[11, 100)` on track 1 clips to `[11, 21)`, a requested range
`[21, 30)` fails by SUMMARY-11, and any range on track 3 fails by
SUMMARY-12.

**Sample extents exclude marks** (test
`summary_shows_full_sample_extents_on_the_recording_clock`). Track 1
`worker` is points, time, with samples at ticks 120 (weight 7000) and
140 (weight 5000) and a mark at tick 160. Track 2 `marks` is points,
count, with only a mark at tick 100. The origin is 100. The summary
contains `sample times [20..41) ns` exactly once (on track 1; the mark
at 60 does not extend it, and track 2 has no samples). With the range
`[0..21)` the selection line contains
`observations 1   marks 0   weight 7000 ns`.

**Combined track** (test
`combined_tracks_keep_the_clock_and_the_weight_of_each_sample`). Track 1
`second` has samples at ticks 111 (weight 19) and 140 (weight 300).
Track 2 `first` has samples at ticks 103 (weight 500) and 110
(weight 7). The origin is 100. Selecting the list `2,1` adds track 3
named `Combined tracks 2,1` with total 826 and domain `[0, 41)`. With
the range `[10..40)` the summary contains `Combined tracks 2,1` and
`observations 2   marks 0   weight 26 ns` (the samples at 10 and 11).

**Draw trace** (tests in the Chrome trace importer). A profile without
draws prints no `Presentation` text at all. A profile with draws ends
with the Presentation section, followed only by notes.

## Old tests mapped to rules

| Old test | Rules |
| --- | --- |
| `ranges_use_one_clock_and_never_infer_a_timestamp_from_a_weight` | SUMMARY-10, 11, 12, 21, 27 |
| `summary_shows_full_sample_extents_on_the_recording_clock` | SUMMARY-17, 21 |
| `combined_tracks_keep_the_clock_and_the_weight_of_each_sample` | SUMMARY-7, 21 |
| `a_draw_trace_report_leads_with_the_summary_verdict` | SUMMARY-28 |
| `the_toolkit_writer_and_this_reader_agree_on_every_draw` | SUMMARY-13, 28, 29 |
| `the_table_needs_every_dispatch_marker_to_carry_its_draw` | SUMMARY-28 |
| `load_or_a_filename_opens_the_same_recording` (argument parsing) | SUMMARY-5 |

## Weaknesses and open questions

Ambiguous or hard to parse:

1. Fields are separated by runs of spaces and nothing is quoted. Track
   names can contain runs of spaces (perf names contain two). Function
   names contain spaces and are split from the detail by two spaces, so
   a program cannot tell where the name ends.
2. Rows with an empty detail end in trailing whitespace (SUMMARY-25).
3. Numbers wider than the column push the rest of the row right
   (SUMMARY-15, SUMMARY-25).
4. The same fact is written two ways: `5 observations` in the track
   list, `observations 4` on the selection line.
5. `1 tracks`, `1 marks`, `1 observations` are never singular.
6. Control characters become spaces, but bidirectional controls and
   other invisible characters pass through. The Markdown report escapes
   them; the summary does not. A hostile symbol name can still reorder
   what a terminal shows.
7. Notes sit directly under the table, or under the gap table of the
   Presentation section, with no blank line. They are easy to miss.
8. Errors are plain strings that quote old flag names. The old binary
   prints them in debug form (`Error: "..."`).

Numbers that can mislead:

9. The track list shows whole-track counts and totals. The table below
   shows the selection. Nothing on the track lines says they ignore the
   range.
10. `sample times` covers samples only. A mark outside it is invisible
    in the list, and intervals tracks show no extent at all.
11. The percent is computed as `self * (100 / total)`. The report
    computes the same share as `100 * self / total` and prints
    `<0.01%` for tiny values where the summary prints `0.00%`. The two
    forms can disagree in the last digit. The charter requires one
    answer.
12. Weights above 2^53 lose precision in the percent.
13. Everything is in nanoseconds while the range is entered in
    milliseconds. A long recording prints 12-digit numbers with no
    separators.
14. The 20-row limit is silent. A reader cannot tell 20 functions from
    2000.
15. The Presentation section always covers the whole recording, even
    when the table above it covers a narrow range.
16. The default track changes when a range is given (SUMMARY-9), with
    no message.
17. An empty selection prints no explicit statement (SUMMARY-27).
18. `Clock origin` has no stated meaning in the output. It is an input
    clock tick, not a wall-clock time, and it can be negative.

Missing information:

19. The input file name, the tool version and the command are absent.
    The source label names only the format.
20. Thread CPU time (SUMMARY-30) and perf events (SUMMARY-31) have no
    output of their own. Open question: should the new summary print
    attributed and raw thread CPU per track when the recording has it?
21. No sampling interval, no samples per second, no selection length in
    human units, no share of the track covered by the selection.
22. No total percent, no caller of a hot function, no call tree, no
    inverted tree. A performance engineer usually wants at least the
    heaviest caller path of each hot function; the Markdown report has
    it and the summary does not.
23. No count of functions, stacks or dropped rows.
24. No statement of the aggregate selection range (SUMMARY-22).

Looks accidental:

25. The two messages of SUMMARY-4 for the same mistake.
26. `1 tracks`.
27. The trailing two spaces of SUMMARY-25.
28. The fallback to track 1 in SUMMARY-9, which exists only to reach
    the error of SUMMARY-12.

What a stable JSON form must carry:

- Schema version and tool version.
- Input: file path as given, detected format (the source label), and
  for a comparison the role of each input.
- Profile: track count, symbol count, clock origin (as a string or a
  wide integer, it does not fit 64 bits), recording length in ns, notes
  as an array of strings with no character replaced.
- Per track: 1-based number, name, kind, unit, perf event if any,
  record count, mark count, whole-track weight, sample extent
  (first and one-past-last, or null), full extent including marks,
  whether it is a combined track and its member numbers, thread CPU
  totals if present (raw, attributed, missing count).
- Selection: track number, range start and end in ns (null for
  aggregate, or the weight range), whether the range was explicit and
  whether it was clipped, record count, mark count, weight, unit.
- Functions: for every function in the hot list, or with an explicit
  limit and a `truncated` count: name, detail, self weight, total
  weight as integers. Shares should be derivable from integers; if a
  share is included, state its denominator.
- The Presentation facts of `presentation.md`, with a marker that they
  cover the whole recording.
- Row limits applied and the number of rows left out.
