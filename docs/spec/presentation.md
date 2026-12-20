# Presentation: which draws reached the display

This spec describes how the old tool judges the draws of a toolkit draw
trace and what it prints about them. The printed text is the
Presentation section. It appears in the text summary
(`output-summary.md`, SUMMARY-28) and in the Markdown report
(`output-report.md`, REPORT-12).

## Scope

In scope: the draw row and its fields, the verdict of one draw, late
runs, display times, long gaps, the "not dispatched" count, the two
distributions, and the exact printed text.

Out of scope: how the rows are read from a trace file. That belongs to
the import spec. The contract this spec relies on is stated in
PRESENT-1 to PRESENT-3.

## The draw row

**PRESENT-1.** A draw trace is a list of draw rows. Row order is the
order in which the dispatch markers appear in the trace. Rows are never
re-sorted by time for the row-order rules below (late runs, "between",
"not dispatched"). Row index 0 is the first row.

**PRESENT-2.** Each row has these fields. All times are signed 64-bit
nanoseconds on the profile clock (the same clock the summary prints,
with the clock origin already subtracted). A time can be negative.

| Field | Type | Meaning | Old trace source |
| --- | --- | --- | --- |
| dispatch | time | When the frame was dispatched to the application. | `ts` of the dispatch marker (microseconds, so `1000 * ts`), minus the origin |
| target | time | The display time the frame aimed for. For immediate and resize frames it is an estimate. | `target_ns`, minus the origin |
| interval | unsigned 64-bit ns | The refresh interval the frame carried. Zero means the frame had none, as a synchronous flush. | `interval_ns` |
| serial | optional unsigned 64-bit | The submission serial. Absent means the draw was never submitted. | `serial` (may be null) |
| presented | optional time | The display time the host reported for the draw. Absent means no report. | `presented_ns` (may be null), minus the origin |
| render end | optional time | The end of the render call that followed the dispatch. Absent when the trace has no such span. | end of the first `render` span at or after the dispatch marker on the draw thread, minus the origin |
| skipped | boolean | The draw was skipped. | `skipped` |
| dropped | boolean | The host reported the draw as dropped. | `dropped` |
| next | optional boolean | Whether the draw asked for the next frame. Absent (unknown) in traces from writers that did not say. | present when the marker carries a `cause`; true when it also carries a `next` |

**PRESENT-3.** A profile either has a complete table or none. The
import spec drops the whole table when any dispatch marker cannot be
read as a full row on the draw thread, and attaches the note
`Skipped the presentation table: dispatch markers without frame arguments or on another thread ({count})`
when at least one row had been read. With no rows, nothing in this spec
is printed and the word `Presentation` does not appear in any output. A
trace whose markers carry no arguments at all gets no table and no note.

Example of the clock (old test): a dispatch marker at `ts` 1000.000
with `target_ns` 17000000 and `presented_ns` 18000000, followed by a
`render` span at `ts` 1100.000 with `dur` 200. The origin is 1000000 ns.
The row is dispatch 0, target 16000000, presented 17000000, render end
300000.

## The verdict of one draw

**PRESENT-4.** Every draw gets exactly one verdict. The conditions are
tested in this order and the first match wins.

| Order | Condition | Verdict |
| --- | --- | --- |
| 1 | serial is absent, or skipped is true | unsubmitted |
| 2 | dropped is true | dropped |
| 3 | presented is absent | missing |
| 4 | interval is 0 | no interval |
| 5 | `presented - target > interval + floor(interval / 2)` | late |
| 6 | otherwise | on time |

So a skipped draw that is also dropped is unsubmitted, and a dropped
draw with a display time is dropped.

**PRESENT-5.** The lateness test uses integers only. Let
`lag = presented - target` (signed, computed without overflow) and
`slack = interval + floor(interval / 2)`. The draw is late exactly when
`lag > slack`. A lag equal to the slack is on time. A negative lag
(shown before its target) is on time; there is no lower bound.

**PRESENT-6.** A late draw carries a count of refreshes beyond the
healthy lag: `ceil((lag - slack) / interval)`, at least 1. If the count
does not fit an unsigned 64-bit integer it is clamped to the largest
such value.

**PRESENT-7.** For an odd interval the slack is rounded down by half a
nanosecond. With interval 16666667 the slack is 25000000, not
25000000.5.

Why 1.5: a healthy draw is shown about one refresh after its target, so
a tolerance of half a refresh would be too tight. The host applies the
same 1.5 rule, but only to clock frames. This verdict applies it to
every frame, including immediate and resize frames whose target is an
estimate.

### Worked verdicts

Interval 1000, target 10000 (the old boundary test):

| presented | lag | lag - slack | Verdict |
| --- | --- | --- | --- |
| 11500 | 1500 | 0 | on time |
| 11501 | 1501 | 1 | late, 1 refresh (`ceil(1 / 1000)`) |
| 12500 | 2500 | 1000 | late, 1 refresh (`ceil(1000 / 1000)`) |
| 12501 | 2501 | 1001 | late, 2 refreshes (`ceil(1001 / 1000)`) |
| 9990 | -10 | -1510 | on time |

Interval 16666667 (60 Hz), target 100000000, slack 25000000:

| Row | Verdict | Why |
| --- | --- | --- |
| serial 7, presented 116666667 | on time | lag 16666667 is at most 25000000 |
| serial 7, presented 125000000 | on time | lag equals the slack |
| serial 7, presented 125000001 | late, 1 refresh | over by 1, `ceil(1 / 16666667) = 1` |
| serial 7, presented 133333334 | late, 1 refresh | lag 33333334, over by 8333334 |
| serial 7, presented 150000000 | late, 2 refreshes | lag 50000000, over by 25000000, `ceil(25000000 / 16666667) = 2` |
| serial 7, dropped, presented absent | dropped | rule 2 |
| serial 7, dropped, presented 116666667 | dropped | rule 2 comes before the display time |
| serial 7, not dropped, presented absent | missing | rule 3 |
| serial absent | unsubmitted | rule 1 |
| serial 7, skipped | unsubmitted | rule 1 |
| serial 7, skipped and dropped | unsubmitted | rule 1 comes first |
| serial 7, interval 0, presented 116666667 | no interval | rule 4; lateness is not judged |
| serial 7, interval 0, presented absent | missing | rule 3 comes before rule 4 |

## Counts and late runs

**PRESENT-8.** The section counts the draws of each verdict over the
whole table. The six counts sum to the number of rows.

**PRESENT-9.** A late run is counted in row order. A late draw adds one
to the current run. An on-time draw resets the run to zero. A draw with
any other verdict (dropped, missing, unsubmitted, no interval) neither
ends the run nor lengthens it. The section reports the longest run and
the largest refresh count of PRESENT-6 over all late draws.

Reason given by the old tool: only an on-time draw shows that the
display caught up. This differs from the host, which resets its own
late state at a missing or dropped receipt.

Example: verdicts in row order `late, dropped, late, unsubmitted,
on time, late` give a longest run of 2.

## Display times and long gaps

**PRESENT-10.** A display time is a distinct value of `presented`. Every
row with a display time takes part, whatever its verdict. This includes
dropped, skipped and no-interval rows that carry a display time. Rows
with the same display time form one group. The count of groups is the
"Displayed" number.

**PRESENT-11.** Each group has: its time; its interval, which is the
largest interval among its rows; its first row (lowest row index); its
last row (highest row index).

**PRESENT-12.** Groups are ordered by display time. For each pair of
adjacent groups A then B:

- `span = B.time - A.time`, computed without overflow. It is positive.
- `interval = max(A.interval, B.interval)`.
- The pair is a long gap exactly when `interval > 0` and
  `2 * span >= 3 * interval`, in integers.

So the threshold is 1.5 times the slower of the two adjacent refreshes,
and it is inclusive: a span of exactly 1.5 intervals is long. This
differs from PRESENT-5, where a lag of exactly 1.5 intervals is on
time. When both groups have interval 0, no gap is long.

**PRESENT-13.** A long gap records: start (A's time), end (B's time),
span, interval (the one used in PRESENT-12), the ending row (B's first
row), and "between": the number of rows whose index is above A's last
row and below B's first row, or 0 when B's first row does not come
after A's last row.

### Worked gaps

Rows are `(presented, interval)` in row order (old boundary test):

| Rows | Result |
| --- | --- |
| `(0, 1000)`, `(1499, 1000)` | no gap: `2 * 1499 = 2998 < 3000` |
| `(0, 1000)`, `(1500, 1000)` | one gap: `3000 >= 3000` |
| `(0, 1000)`, `(3000, 1000)`, `(3000, 1000)` | one gap of span 3000. The two equal times count once. The ending row is index 1, the first of them. |
| `(0, 1000)`, `(2000, 1400)` | no gap: the slower refresh 1400 sets the threshold, `4000 < 4200` |
| `(0, 0)`, `(5000, 0)` | no gap: there is no refresh interval |

A 60 Hz example. Row 2 is shown at 66666668 with interval 16666667.
Row 3 is shown at 100000002 with the same interval. Span 33333334.
`2 * 33333334 = 66666668 >= 3 * 16666667 = 50000001`, so it is a long
gap of `33333334 / 16666667 = 2.00` refreshes, ended by row 3, with 0
rows between.

## Not dispatched

The "not dispatched" number counts refreshes the host let pass while the
application was waiting for a frame it had asked for.

**PRESENT-14.** The number exists only when the table has at least one
row and the first row's `next` field is known. Otherwise the line is not
printed at all. Only the first row is checked for this.

**PRESENT-15.** The number is the sum of a contribution from each pair
of adjacent rows A then B, in row order. A pair contributes only when
all of these hold: A's `next` is true, A's interval is not 0, and A's
render end is known. Otherwise it contributes 0.

**PRESENT-16.** For a contributing pair, with `i = A.interval` and all
arithmetic in wide signed integers with floor division:

```
steps = floor((B.target - A.target + floor(i / 2)) / i)
idle  = A.render_end + i - A.target
first = max(1, ceil(idle / i))
contribution = steps - first     when that is 0 or more, else 0
```

`steps` is the number of whole refreshes between the two targets,
rounded to nearest. The refresh targets `A.target + k * i` for
`first <= k < steps` got no dispatch. `first` is the first refresh whose
target lies at least one interval after A's render call ended; an
earlier refresh is one the draw itself ran past, and it does not count.

**PRESENT-17.** A known result of 0 is printed as 0. The line is
omitted only by PRESENT-14.

### Worked example

A has target 1000, interval 1000, and asked for the next frame. B has
target 3000. The refresh at 2000 got no dispatch. `steps = floor((2000 +
500) / 1000) = 2`.

| A's render end | A's next | idle | first | Contribution |
| --- | --- | --- | --- | --- |
| 1000 | true | 1000 | 1 | 1 |
| 1001 | true | 1001 | 2 | 0: the draw ran past the dispatch time of the refresh at 2000 |
| 300 | false | not used | not used | 0: the draw did not ask |

In all three cases the number is known, so the line is printed.

## Distributions

**PRESENT-18.** Two distributions are computed over the rows that have a
display time and a nonzero interval, whatever their verdict:

| Label | Value per row |
| --- | --- |
| `Behind target` | `(presented - target) / interval` |
| `Age at display` | `(presented - dispatch) / interval` |

The difference is taken in integers, then both operands are converted to
64-bit floating point and divided. The unit is refreshes.

**PRESENT-19.** Each distribution reports p50, p95 and the maximum. The
percentile is nearest rank on the values sorted ascending: for `n`
values and percentile `p`, take the value at 1-based position
`ceil(n * p / 100)`.

Example: nine values `0, 0, 1, 1, 1, 1, 1, 2, 2`. p50 is position
`ceil(4.5) = 5`, value 1. p95 is position `ceil(8.55) = 9`, value 2.

## The printed section

**PRESENT-20.** The section is plain text, one fact per line, in the
order of PRESENT-21 to PRESENT-27. Every line ends with a newline. The
section covers the whole recording, never a selection.

**PRESENT-21.** The first line is
`Presentation  |  {n} draws, whole recording`, with `1 draw` when there
is exactly one row.

**PRESENT-22.** Count lines have the form
`{label}{count}   {definition}`: the label left-aligned and padded to
14 characters, the count right-aligned in 7, three spaces, then a fixed
definition. The lines, in order:

| Label | Count | Definition text | Printed |
| --- | --- | --- | --- |
| `On time` | on-time draws | `shown at most 1.5 refreshes after target_ns` | always |
| `Late` | late draws | `shown more than 1.5 refreshes after target_ns` plus the suffix of PRESENT-23 | always |
| `Dropped` | dropped draws | `dropped: true` | always |
| `Missing` | missing draws | `serial set, presented_ns null` | always |
| `Unsubmitted` | unsubmitted draws | `serial null or skipped: true` | always |
| `No interval` | no-interval draws | `shown, interval_ns 0: no refresh to judge by` | only when the count is above 0 |
| `Not dispatched` | PRESENT-14 to 16 | `no dispatch for target_ns at least one interval after the render end of a draw that asked` | only when known |
| `Displayed` | display times | PRESENT-24 | always |

A count of zero still prints its definition.

**PRESENT-23.** When the late count is above 0, the `Late` definition
continues with
`, longest run {r} (ended only by an on-time draw), worst {w} refreshes late`,
where `{r}` is the longest run and `{w}` the worst refresh count. The
word is `refresh` when `{w}` is 1.

**PRESENT-24.** The `Displayed` definition is
`distinct presented_ns, long gaps {g} (next presented_ns at least 1.5 * interval_ns later, the largest nonzero interval_ns shown at either time)`,
where `{g}` is the number of long gaps (all of them, not only the ten
listed).

**PRESENT-25.** When the displayed count is 0, the next line is
`No draw reached the display.` and no distribution is printed.

**PRESENT-26.** Otherwise each distribution with at least one value
prints one line: the label left-aligned and padded to 17 characters,
then
`p50 {a}   p95 {b}   max {c} refreshes   {formula}`, each number with
exactly three decimals. `Behind target` comes first with the formula
`(presented_ns - target_ns) / interval_ns`. `Age at display` follows
with `(presented_ns - 1000 * ts) / interval_ns`. A distribution with no
values (every displayed row has interval 0) prints nothing.

**PRESENT-27.** When there is at least one long gap, a blank line and
the gap table follow:

```
Long gaps  |  next presented_ns at least 1.5 * interval_ns later, longest first, at most 10
    Start ms        End ms   Refreshes   Ended by
```

The header is `Start ms` right-aligned in 12, two spaces, `End ms`
right-aligned in 12, two spaces, `Refreshes` right-aligned in 10, three
spaces, `Ended by`. Gaps are sorted by span descending, then by start
ascending. At most the first 10 are listed. Each row prints:

- start and end in milliseconds on the profile clock (nanoseconds
  divided by 1000000 in floating point), three decimals, right-aligned
  in 12;
- `span / interval` in floating point, two decimals, right-aligned
  in 10, using the gap's interval of PRESENT-13;
- three spaces and the description of PRESENT-28.

**PRESENT-28.** The `Ended by` text describes the gap's ending row. It
is built from these parts, in order, joined as shown:

1. `serial {n}`, or `no serial` when the row has none.
2. The row's verdict: `, on time`, `, {n} refreshes late` (`refresh`
   when n is 1), `, dropped`, `, missing`, `, unsubmitted`, or
   `, no interval`. (An ending row always has a display time, so
   `missing` cannot occur.)
3. Only when the row has a render end and a nonzero interval:
   `, render ended {d} ms after its target` when the render end is
   later than the target, else `, render ended {d} ms before its
   target`. `{d}` is the absolute difference in milliseconds with three
   decimals. An exact tie prints `0.000 ms before`.
4. `, {b} draws dispatched in between`, with `1 draw` when b is 1.
   `{b}` is the "between" count of PRESENT-13.

## Complete worked example

This is the fixture of the old writer-and-reader test. `I` is 16666667.
Times are in units of `I` after the origin unless a unit is given. There
are 13 rows. Every row asked for the next frame. Each render call ends
300000 ns after its dispatch, except row 3, whose render ends 1000000 ns
after its target.

| Row | Serial | Interval | Dispatch | Target | Presented | Flags | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0 | 1 | I | 0 | 1 | 2 | | on time (lag 1) |
| 1 | 2 | I | 1 | 2 | 3 | | on time |
| 2 | 3 | I | 2 | 3 | 4 | | on time |
| 3 | 4 | I | 3 | 4 | 6 | | late 1 (lag 2) |
| 4 | 5 | I | 4 | 5 | absent | dropped | dropped |
| 5 | 6 | I | 5 | 6 | 8 | | late 1 |
| 6 | absent | I | 6 | 7 | absent | skipped | unsubmitted |
| 7 | 7 | I | 7 | 8 | 9 | | on time |
| 8 | 8 | I | 8 | 9 | absent | | missing |
| 9 | 9 | 0 | 9 | 9 | 10 | | no interval |
| 10 | 10 | 2 I | 10 | 12 | 12 | | on time (lag 0) |
| 11 | 11 | I | 11 | 12 | 12 | | on time |
| 12 | 12 | I | 14 | 15 | 16 | | on time |

Derivations:

- Late run: rows 3 and 5 are late. The dropped row 4 between them and
  the unsubmitted row 6 after them do not end the run. Row 7 does. The
  longest run is 2 and the worst lateness is 1 refresh.
- Display times: 2, 3, 4, 6, 8, 9, 10, 12, 16. Rows 10 and 11 share 12.
  Nine groups.
- Long gaps: 4 to 6 (span 2 I, interval I, ended by row 3, 0 between);
  6 to 8 (span 2 I, interval I, ended by row 5, 1 between: row 4);
  12 to 16 (span 4 I, interval 2 I because row 10 is in the group at
  12, ended by row 12, 0 between). The pair 10 to 12 has span 2 I and
  interval 2 I, so `4 I < 6 I` and it is not long. The pair 9 to 10 has
  span I. Three long gaps.
- Not dispatched: only the pair of rows 11 and 12 contributes.
  `steps = floor((3 I + floor(I / 2)) / I) = 3`,
  `idle = 300000`, `first = 1`, contribution 2. The pair of rows 3 and
  4 has `steps = 1` and `first = 2`, so it contributes 0. Total 2.
- Behind target, over rows 0, 1, 2, 3, 5, 7, 10, 11, 12:
  `1, 1, 1, 2, 2, 1, 0, 0, 1`. Sorted: `0, 0, 1, 1, 1, 1, 1, 2, 2`.
  p50 1, p95 2, max 2.
- Age at display, same rows: `2, 2, 2, 3, 3, 2, 1, 1, 2`. p50 2, p95 3,
  max 3.

Exact section text:

```
Presentation  |  13 draws, whole recording
On time             7   shown at most 1.5 refreshes after target_ns
Late                2   shown more than 1.5 refreshes after target_ns, longest run 2 (ended only by an on-time draw), worst 1 refresh late
Dropped             1   dropped: true
Missing             1   serial set, presented_ns null
Unsubmitted         1   serial null or skipped: true
No interval         1   shown, interval_ns 0: no refresh to judge by
Not dispatched      2   no dispatch for target_ns at least one interval after the render end of a draw that asked
Displayed           9   distinct presented_ns, long gaps 3 (next presented_ns at least 1.5 * interval_ns later, the largest nonzero interval_ns shown at either time)
Behind target    p50 1.000   p95 2.000   max 2.000 refreshes   (presented_ns - target_ns) / interval_ns
Age at display   p50 2.000   p95 3.000   max 3.000 refreshes   (presented_ns - 1000 * ts) / interval_ns

Long gaps  |  next presented_ns at least 1.5 * interval_ns later, longest first, at most 10
    Start ms        End ms   Refreshes   Ended by
     200.000       266.667        2.00   serial 12, on time, render ended 16.367 ms before its target, 0 draws dispatched in between
      66.667       100.000        2.00   serial 4, 1 refresh late, render ended 1.000 ms after its target, 0 draws dispatched in between
     100.000       133.333        2.00   serial 6, 1 refresh late, render ended 16.367 ms before its target, 1 draw dispatched in between
```

The gap from 200.000 comes first because its span is the longest
(4 I). The other two tie on span and are ordered by start.

A second, minimal example (old report test). One row: dispatch 0,
target 1000, interval 1000, serial 1, presented 2000, render end 300,
not skipped, not dropped, `next` unknown. The lag is 1000, so the draw
is on time. Exact section text:

```
Presentation  |  1 draw, whole recording
On time             1   shown at most 1.5 refreshes after target_ns
Late                0   shown more than 1.5 refreshes after target_ns
Dropped             0   dropped: true
Missing             0   serial set, presented_ns null
Unsubmitted         0   serial null or skipped: true
Displayed           1   distinct presented_ns, long gaps 0 (next presented_ns at least 1.5 * interval_ns later, the largest nonzero interval_ns shown at either time)
Behind target    p50 1.000   p95 1.000   max 1.000 refreshes   (presented_ns - target_ns) / interval_ns
Age at display   p50 2.000   p95 2.000   max 2.000 refreshes   (presented_ns - 1000 * ts) / interval_ns
```

There is no `No interval` line (count 0), no `Not dispatched` line
(`next` unknown) and no gap table. The old test asserts the `Late` and
`Displayed` lines of this example literally.

## Old tests mapped to rules

| Old test | Rules |
| --- | --- |
| `rules_hold_at_their_boundaries` | PRESENT-5, 6, 10, 12, 13 |
| `not_dispatched_counts_only_refreshes_the_application_waited_for` | PRESENT-15, 16, 17 |
| `the_toolkit_writer_and_this_reader_agree_on_every_draw` | PRESENT-8, 9, 10 to 13, 14 to 16, 18, 19, 21 to 28 |
| `the_table_needs_every_dispatch_marker_to_carry_its_draw` | PRESENT-2, 3, 14 |
| `a_draw_trace_report_leads_with_the_summary_verdict` | PRESENT-21, 22, 24, and REPORT-12 |

The writer-and-reader test also checks that the number of long gaps
equals the number of `long presentation gap` markers the toolkit writer
puts in the same trace. The reader and the writer must keep the same
gap rule.

## Weaknesses and open questions

Ambiguous or hard to parse:

1. Definitions are free text on the same line as the count. A program
   must match labels by position. The `Late` line changes shape when
   the count is above 0.
2. Lines appear and disappear (`No interval`, `Not dispatched`, the two
   distributions, the gap table). A missing `Not dispatched` line means
   "unknown", which a reader can confuse with zero.
3. The `Ended by` column is a comma-joined sentence with optional parts.
4. Gap rows identify the ending draw by serial only. A serial can be
   absent, and nothing gives the row index or the dispatch time.
5. Gap times are milliseconds with three decimals. The inputs are
   nanoseconds. Two gaps can print the same start.
6. The formulas name fields of the old trace format (`presented_ns`,
   `target_ns`, `interval_ns`, `ts`). The charter replaces that format
   with an app-agnostic frame recording, so `1000 * ts` will mean
   nothing to its readers.

Numbers that can mislead:

7. `Displayed` counts the display time of every row that has one,
   including dropped and skipped rows (PRESENT-10). The distributions
   include them too (PRESENT-18). A dropped draw with a display time is
   counted as dropped and as displayed.
8. The two 1.5 thresholds differ at the boundary: a lag of exactly 1.5
   intervals is on time, a gap of exactly 1.5 intervals is long. For an
   odd interval the lateness slack is rounded down by half a
   nanosecond (PRESENT-7).
9. The gap rule uses the larger interval of the two display times. With
   mixed refresh rates a gap can be long by the faster rate and still
   not be listed.
10. `Not dispatched` cannot tell a missed dispatch from a hidden window
    or a host that skips a tick on purpose. The old documentation says
    so; the output does not.
11. `Not dispatched` skips, without notice, every pair whose first draw
    has no render end (PRESENT-15). Its presence depends on the first
    row only (PRESENT-14); later rows with an unknown `next` count as
    "did not ask".
12. `Missing` includes the last draws of a recording that simply ended
    before their display report arrived.
13. The lateness rule is applied to immediate and resize frames, whose
    target is an estimate. The output does not break counts down by
    frame kind. The old documentation notes that resize frames were
    never measured.
14. Late runs follow row order, and "between" follows row order, while
    gaps follow display-time order. A trace whose rows are not in time
    order gives odd "between" values.
15. p50 and p95 by nearest rank over a handful of values look more
    precise than they are. The value count is not printed.
16. The section covers the whole recording even when the surrounding
    output covers a range. Only the first line says so.
17. `unsubmitted` merges two causes: no serial, and skipped.

Missing information:

18. No list of late draws. Only gaps are listed, and only ten.
19. No refresh rate, no recording length, no draws per second.
20. No count of draws by frame kind or by cause.
21. No link from a gap or a late draw to the stack samples inside it,
    which is the question a performance engineer asks next.
22. No count of the gaps left out of the table beyond the total on the
    `Displayed` line.

Looks accidental or unspecified:

23. The sum of PRESENT-15 has no stated overflow behavior. Hostile
    targets can make two contributions exceed 64 bits. The new
    implementation must not panic; saturating is the obvious choice.
24. The gap table converts 64-bit nanoseconds to floating-point
    milliseconds, which loses precision for very large times.
25. PRESENT-28 prints `0.000 ms before its target` for an exact tie.
26. Whether a verdict should exist at all for a row whose `presented`
    is earlier than its `dispatch` is not addressed; such a row is
    on time.

What a stable JSON form must carry:

- The scope (whole recording) and the row count.
- The thresholds as data: the lateness slack rule and the gap rule,
  each with its numerator and denominator (3/2), so a reader does not
  parse prose.
- Per verdict: the count. For late: the longest run and the worst
  refresh count. For "not dispatched": the count or an explicit
  "unknown" with the reason (no `next` information), plus the number of
  pairs skipped for lack of a render end.
- Display times: the count of distinct times, and separately how many
  rows with a display time were dropped or unsubmitted.
- Each distribution: its name, the definition of numerator and
  denominator by field, the value count, p50, p95, max.
- Every long gap, not only ten, or a stated limit with the number left
  out: start and end in integer nanoseconds, span, interval used, the
  ending row's index, serial, verdict, lateness count, render end
  relative to target in nanoseconds, and the "between" count.
- Optionally the per-row verdicts, so an agent can list late draws or
  join them with stack samples.
