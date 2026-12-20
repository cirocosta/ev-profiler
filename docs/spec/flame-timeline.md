# Flame graph, time view and axes: the computations

This spec describes the computations behind the charts of the old stack
viewer: the flame graph layout, the time view ("stack chart"), the
overview histogram, and the integer axes they share. The new core
library (`ev-profile`) owns these computations. Every rule here can be
tested without a window.

What the viewer does with the results (panes, input, colors) is in
`view-old.md`. This file stops at "which box, at which pixel column,
with which label".

Sources in the old crate: `src/profile/graph.rs`,
`src/profile/timeline.rs`, `src/profile/axis.rs`,
`src/profile/analysis.rs` and `src/profile/relations.rs` (only what the
charts consume), `src/profile/tests.rs`. Three things the charts need
live outside `src/profile/` in the old code and are specified here
because they are pure computations: the projection of bars to pixels
(`src/explore/chart.rs`), the time ruler and the timestamp format
(`src/explore/time.rs`), and the unit formatting and the initial camera
(`src/explore.rs`). `src/profile/axis.rs` holds no tick or label logic,
only the zoomable window and the overview bins.

## Scope

In scope: the zoomable integer window and its clamping; conversion
between positions and ticks; ruler divisions and labels; unit and
percent formatting; flame bar offsets, rows, queries, culling and
labels; overview bins; time view columns, representatives, tiles and
mark flags; the merged order of samples and marks; what is recomputed
when.

Out of scope: how costs are aggregated (`model.md`, COST and CALL
rules), how recordings are decoded, the layout of the window.

## What the charts need from the model

The old model differs from `model.md`. This table states each need in
the new model's terms.

| Need | Old code | New model |
| --- | --- | --- |
| A selection | One track and one half-open range. Several tracks only through a temporary combined track made on the command line. | A selection (SEL-1 to SEL-8). The old charts never saw more than one track. |
| Which samples are in the range | A point when `start <= at < end`. An interval or aggregate sample when `at < end` and `at + weight > start`. | SEL-5, SEL-6, SEL-7. |
| Self and total cost per path | "direct" and "total", unsigned 64-bit. | COST-1, COST-2. |
| Selection total | The root's total. | COST-3. |
| Children of a path, ordered | Total largest first, then path id. Zero totals left out. | COST-4. |
| Depth of the selection | The largest depth among paths with a nonzero total. 0 when the selection is empty. | Derived from PATH-1 and COST-2. Not named in `model.md`. |
| Function costs and the hot list | Self and total per symbol. Functions ordered by self, then total, then symbol id. The hot list is the prefix with self above zero. | COST-5, COST-6, COST-7. |
| Path depth and parent | Depth is 1 for a path of one symbol. | PATH-1. |
| A child's id is larger than its parent's | Used to propagate costs in one reverse pass. | PATH-2. |
| Samples sorted by position | Binary search by position on one track. | CLOCK-3. |
| Intervals do not overlap | The time view relies on it. | CLOCK-6. |
| Domain of a track | `[0, recording length)` for a timed track. `[0, track total)` for an aggregate track. | SEL-2, CLOCK-4, CLOCK-8. |
| Marks of a track, sorted | A position and a symbol. | TRACK-7, CLOCK-3. |
| Symbol display text | `name` and a free-form `detail`. | `name`, plus `module`, `file`, `line` (SYM-1). Where this spec says "name" it means the new `name`. |
| Filters | None. The viewer has no focus, ignore or search. | FILT-1, FILT-2. The layout rules below take any costs, so a filtered selection needs no layout change. |

Words used below:

| Word | Meaning |
| --- | --- |
| unit | One step of an axis: a tick (nanosecond) on a time axis, one unit of weight on a weight axis. |
| column | One logical pixel of chart width. |
| band | One horizontal row of a chart, 21 logical pixels high. |
| wide integer | An integer of at least 128 bits. |
| round | Round to the nearest integer, halves away from zero. |

## Rules

### The zoomable window

**AXIS-1.** An axis has a full range and a shown range. Both are
half-open ranges of unsigned 64-bit units. The full range is not empty.
The shown range is not empty and lies inside the full range. A new axis
shows its full range.

**AXIS-2.** The old viewer has three axes.

| Axis | Full range | Unit |
| --- | --- | --- |
| Flame graph | `[0, max(selection total, 1))` | weight |
| Time view | the selection range | tick |
| Overview | the domain of the active track | tick, or weight for an aggregate track |

The time view cannot show anything outside the selection range.

**AXIS-3.** An axis keeps two floating point values (64-bit) between
moves: `span`, the wanted width before rounding, and `residual`, the
part of a pan smaller than one unit. A new axis has `span` equal to its
full width and `residual` 0. They exist so that many small zoom or pan
steps add up instead of each rounding to nothing.

**AXIS-4.** Showing a range clips it: start to at least the full start,
end to at most the full end. If the clipped range is empty, nothing
changes. Otherwise it becomes the shown range, `span` becomes its
width and `residual` becomes 0.

**AXIS-5.** A move takes an anchor `a`, a zoom factor `z` and a pan `p`.
The anchor is a position in the shown range, 0 at its left edge and 1 at
its right edge. A zoom factor below 1 zooms in. The pan is in widths of
the shown range before the move. A positive pan moves the window toward
larger units. With `F` the full width and `O` the shown width, both
integers:

1. `span = clamp(span * z, 1, F)`.
2. `N = min(round(span), F)`. This is the new width.
3. `delta = clamp(a, 0, 1) * (O - N) + p * O + residual`, in floating
   point.
4. `origin = shown.start + round(delta)`, in a wide signed integer.
5. `start = clamp(origin, full.start, full.end - N)`.
6. `residual = delta - round(delta)` when `origin` equals `start`,
   otherwise 0.
7. The shown range becomes `[start, start + N)`.

Steps 5 and 7 use integers only, so the window edges are exact at any
distance from zero.

**AXIS-6.** A move does nothing when `z` is not finite, `z <= 0`, `p` is
not finite or `a` is not finite.

**AXIS-7.** The shown width is never below 1 unit and never above the
full width. Zooming out at an edge keeps the window inside the full
range and drops the residual.

**AXIS-8.** The position of a unit `t` in a range is
`(clamp(t, start, end) - start) / max(end - start, 1)`, a floating point
value in 0 to 1. Only the difference is converted to floating point.

**AXIS-9.** The unit at a position `pos` in a range is
`start + min(round(clamp(pos, 0, 1) * (end - start)), end - start)`.
Position 1 gives the range end, which is one past the last unit.

**AXIS-10.** The position of a pointer at `x` over an area that starts
at `area.x` and is `area.w` wide is
`clamp((x - area.x) / max(area.w, 1), 0, 1)`, computed in 32-bit
floating point and then widened.

**AXIS-11.** The zoom ratio shown to the user is
`full width / shown width` in floating point, printed with one decimal
and the suffix `x`, for example `2.0x`.

### Ruler, labels and units

**AXIS-12.** Only the time view has a ruler. The flame graph has no
ruler, no ticks and no labels on its weight axis.

**AXIS-13.** The ruler divides the shown range into equal parts. With
`S` the shown width in ticks and `W` the chart width in logical pixels:

- `longest` is the text `{shown.end / 1000000}.000000 ms` (integer
  division).
- `spacing = max(text width of longest + 16, 138)` pixels.
- `divisions = clamp(floor(W / spacing), 1, S)`.
- Division `i`, for `i` from 0 to `divisions`, is at
  `delta_i = (S * i + floor(divisions / 2)) / divisions`, an integer
  division in wide integers. `delta_0` is 0 and the last delta is `S`.
- Its column is `floor(delta_i * floor(W) / S)` (TIMELINE-8).

The divisions are not round numbers. They are equal fractions of
whatever is shown.

**AXIS-14.** Each division draws a vertical line one pixel wide and a
label with the time `shown.start + delta_i` in the format of AXIS-15.
The last label is right-aligned and ends 4 pixels left of its line. It
is always drawn. Every other label is left-aligned 4 pixels right of its
line. It is drawn only when its line is at or right of the end of the
previous drawn label plus 8 pixels, and when
`x + 12 + label width <= chart right edge - 4 - width of the last label
text for shown.end`.

**AXIS-15.** A timestamp is a tick on the recording clock, printed in
milliseconds without floating point. With `ms = t / 1000000` and
`rest = t % 1000000`:

| Condition | Text | Example |
| --- | --- | --- |
| `rest = 0` | `{ms} ms` | 30071000000 gives `30071 ms` |
| `rest` is a multiple of 1000 | `{ms}.{rest / 1000, 3 digits} ms` | 30071999000 gives `30071.999 ms` |
| otherwise | `{ms}.{rest, 6 digits} ms` | 30071999961 gives `30071.999961 ms` |

The largest tick prints `18446744073709.551615 ms`. There is no other
time unit for timestamps.

**AXIS-16.** An amount is a weight or a width, printed by unit. `n` is
the integer and `f` is `n` as 64-bit floating point.

| Unit | Condition | Text |
| --- | --- | --- |
| time | `n >= 1000000000` | `f / 1e9` with 3 decimals, then ` s` |
| time | `n >= 1000000` | `f / 1e6` with 2 decimals, then ` ms` |
| time | `n >= 1000` | `f / 1e3` with 1 decimal, then ` us` |
| time | otherwise | `{n} ns` |
| bytes | `n >= 1048576` | `f / 1048576` with 2 decimals, then ` MiB` |
| bytes | `n >= 1024` | `f / 1024` with 1 decimal, then ` KiB` |
| bytes | otherwise | `{n} B` |
| samples, count | always | `{n}` |

Decimals are rounded by the standard formatter (the exact binary value
to the nearest decimal). The unit is chosen before rounding, so
999999999 ns prints `1000.00 ms`, 999950 ns prints `1000.0 us` and
1048575 bytes prints `1024.0 KiB`.

**AXIS-17.** A share is `100 * part / max(total, 1)` in 64-bit floating
point (the multiplication first), printed with two decimals and `%`.
The base is always the selection total.

### Flame graph layout

**FLAME-1.** The flame graph folds identical call paths. Its horizontal
axis is weight, not time. It is built from the costs of one selection:
self and total per path, the ordered children of each path, and the
selection depth.

**FLAME-2.** A bar is a path and an integer offset on the weight axis.
Its width is the path's total. It covers `[offset, offset + total)`.

**FLAME-3.** The root has offset 0 and width equal to the selection
total. The root is not drawn and is not in any row.

**FLAME-4.** The children of a path are placed left to right in the
order of COST-4 (total largest first, then path id). The first child
starts at the parent's offset. Each next child starts where the previous
one ends.

**FLAME-5.** The children of a path cover the parent's total minus the
parent's self cost. The self cost is the uncovered part at the right end
of the parent's span. Nothing is drawn there on the child row.

**FLAME-6.** Row `r`, counted from 0, holds the bars of all paths of
depth `r + 1` with a nonzero total, in ascending offset. Bars in a row
do not overlap and their ends ascend too. The number of rows is the
selection depth. Asking for a row at or beyond that number gives an
empty row.

**FLAME-7.** An empty selection (total 0) has no rows.

**FLAME-8.** The bars of a row that intersect a weight range `[a, b)`
are those with `offset < b` and `offset + total > a`. They are found by
two binary searches on the row, so a query costs the logarithm of the
row length plus the number of bars returned.

**FLAME-9.** Each symbol with a bar in the selection has one
representative bar: the bar of the path with the largest self cost, then
the largest total, then the smallest path id, among all paths that end
in that symbol. A symbol without a bar has none. The representative is
what "go to this function" means in the old viewer.

**FLAME-10.** The bar of a given path can be found without a per-path
index. The root and any path with a zero total have no bar. Otherwise
the offset is the sum, over the path and each of its ancestors, of the
totals of the siblings listed before it (FLAME-4). The result equals the
bar in the path's row.

**FLAME-11.** Offsets are relative to the selection, not to the track.
Narrowing the range changes totals, the order of siblings and therefore
every offset.

**FLAME-12.** The flame graph applies no filter and no grouping of its
own. Two paths that end in the same function at different call sites are
two bars. Recursion is drawn as nested bars (PATH-3).

### Flame graph camera

**FLAME-13.** Zooming and panning change only the shown range of the
weight axis (AXIS-2). They never change costs, totals or shares. A share
shown for a bar is always of the selection total (AXIS-17).

**FLAME-14.** The initial focus of a selection is the representative bar
(FLAME-9) of the first function of the hot list. A selection with an
empty hot list has no focus.

**FLAME-15.** The initial top row skips most of a common prefix. Count
`common`: starting at row 0, the number of consecutive rows whose first
bar has `total > selection total * 0.98`, compared in 64-bit floating
point. The initial top row is `max(common - 2, 0)`. Two shared callers
stay visible above the first fork.

**FLAME-16.** The top row is always clamped to
`0 ..= max(selection depth - visible rows, 0)`.

**FLAME-17.** Zooming to a bar shows exactly its span
`[offset, offset + total)` and sets the top row to
`max(depth of the path - 2, 0)`, then FLAME-16 applies. The bar then
sits on the second visible row with its caller above it, unless the
path is one symbol long.

### Flame graph on pixels

**FLAME-18.** A chart of `W` logical pixels shows the weight range of
its axis. For a bar, with `pos` from AXIS-8 over the shown range:

- `left = round(pos(offset) * W)`
- `right = round(pos(offset + total) * W)`

Both are computed in 64-bit floating point and then narrowed.

**FLAME-19.** A bar with `right <= left` is not drawn and cannot be
hovered or clicked. In a run of bars narrower than a pixel, the one bar
that crosses each half-pixel boundary is drawn, one pixel wide.

**FLAME-20.** A drawn bar is the rectangle with
`x = chart.x + left`, `width = max(right - left - 1, 1)`,
`y = chart.y + visible row * 21` and `height = 20`. Neighbors are
therefore one pixel apart, except bars one pixel wide.

**FLAME-21.** The old code skips runs of undrawn bars by binary search:
after an undrawn bar, when more than 8 bars remain in the row slice, it
jumps to the first bar that ends at or after the unit at position
`(left + 0.5) / W` (AXIS-9). This is an optimization. It must not change
which bars are drawn.

**FLAME-22.** A bar wider than 32 pixels carries a label, 6 pixels in
from its left edge, in a width of `bar width - 12`. The label text is:

1. The full name, when `byte length of the name * 6.4 <= width`.
2. Otherwise, cut the name at the first `::<` if there is one. If what
   is left contains `::` and the text after its last `::` is not empty,
   that text.
3. Otherwise the full name.

The chosen text is then truncated to the width with a trailing `...`
(see `view-old.md`, VIEW-80).

**FLAME-23.** The visible rows are the rows from the top row to
`top row + visible rows - 1`. Each visible row costs one range query
(FLAME-8) per painted frame. Nothing else of the layout is touched when
painting.

### Overview bins

**TIMELINE-1.** The overview is a histogram of one whole track over its
domain. It does not depend on the selection. It has a fixed number of
bins `B` (660 in the old viewer, whatever the window width).

**TIMELINE-2.** With `D` the width of the domain, a position `p` falls
in bin `floor((p - domain.start) * B / D)`, computed in wide integers.

**TIMELINE-3.** On a `points` track each sample adds its weight to the
bin of its tick. A sample never spreads over several bins.

**TIMELINE-4.** On an `intervals` track and on an `aggregate` track,
each sample covers the bins from `floor(start * B / D)` up to, but not
including, `ceil(end * B / D)`, where `start` and `end` are relative to
the domain start. Each covered bin becomes the maximum of its value and
the depth of the sample's path. The value of such a bin is a stack
depth, not a weight.

**TIMELINE-5.** A track without samples counts its marks: each mark adds
1 to the bin of its tick. A track with samples ignores its marks here.

**TIMELINE-6.** The peak is the largest bin, 0 for an empty track. A bin
with value 0 draws nothing. Any other bin draws a bar of height
`(area height - 7) * max(value / peak, 0.04)`, in 32-bit floating point.
The bar of bin `i` starts at `area.x + i * area.w / B` and is
`max(area.w / B, 1)` wide.

**TIMELINE-7.** The overview is recomputed only when the active track
changes. Its cost is linear in the samples of the track.

### Time view: columns

**TIMELINE-8.** The time view shows one timed track over a tick range
`[start, end)` in `W` columns. Tick `t` is in column
`floor((t - start) * W / (end - start))`, computed in wide integers.
Aggregate tracks never enter this view. The range is never empty.

**TIMELINE-9.** A viewport is the tick range, the column count, the top
row, the number of rows and the selected sample, if any. The result of
the computation is, per column, a group of samples and one
representative, plus the tiles of TIMELINE-17 and the flags of
TIMELINE-22.

**TIMELINE-10.** On a `points` track a sample occupies exactly the one
column of its tick, whatever its weight and whatever the zoom. When a
tick spans several columns, the sample is in the first of them and the
others stay empty. Weight is never drawn as duration.

**TIMELINE-11.** The group of a `points` column is every sample of the
view whose tick falls in the column. Samples are consecutive in the
track, so a group is a range of sample indices `[first, first + count)`.
A column without samples is empty.

**TIMELINE-12.** The representative of a `points` column is the selected
sample when it belongs to the group. Otherwise it is the sample at index
`first + floor(count / 2)`: the middle of the group, the later one of
the two middles when the count is even. Weight and path play no part.

**TIMELINE-13.** On an `intervals` track the group of a column is every
sample that overlaps the column, tested exactly. With
`scaled(t) = t * W` and `S = end - start`, column `x` covers scaled
positions `[scaled(start) + x * S, scaled(start) + (x + 1) * S)`. A
sample overlaps it when `scaled(its start) < column right` and
`scaled(its end) > column left`. A sample that spans several columns is
in the group of each. A column no sample overlaps is empty.

**TIMELINE-14.** The representative of an `intervals` column is:

1. The selected sample, when it belongs to the group.
2. Otherwise, for a group of one, that sample.
3. Otherwise the sample under the middle of the column: with
   `mid = column right - ceil(S / 2)` in scaled positions, the first
   sample of the group whose scaled end is above `mid`, if its scaled
   start is at or below `mid`.
4. Otherwise (the middle falls in a gap) the first sample of the group.

**TIMELINE-15.** The time view reports how many samples of the view are
not drawn, as one number, "grouped". For `points` it is the samples in
the view minus the number of filled columns. For `intervals` it is the
samples in the view minus the number of distinct representatives.

**TIMELINE-16.** Empty columns stay empty. Nothing is interpolated
between two samples and no sample is stretched to the next one.

### Time view: tiles

**TIMELINE-17.** Tiles are computed per row from the representatives
only. Scan the columns from the left. A run is a maximal sequence of
adjacent filled columns whose representatives have the same path (two
different samples with the same path make one run). For each run
`[x0, x1)`, walk from the representative's path up through its
ancestors. A path of depth `d` belongs to row `d - 1 - top row`.

- A row below 0 stops the walk. All remaining ancestors are above the
  view.
- A row at or beyond the number of rows is skipped. The walk continues.
- Otherwise: if the last tile of that row ends at `x0` and has the same
  path, extend it to `x1`. If not, append the tile
  `(path, x0, x1)`.

**TIMELINE-18.** It follows that the tile of a caller continues across
adjacent runs of different callees, and breaks wherever a column is
empty or the caller's path changes. Tiles of one row are in ascending
column order and do not overlap.

**TIMELINE-19.** Two queries exist per viewport. The path at column `x`
and row `y` is the path of the tile of row `y` that contains `x`, or
none. The observation at column `x` is the representative and the group
of that column, or none for an empty column. Drawing, hover and click
use these same answers.

**TIMELINE-20.** A tile is drawn at `x = chart.x + start column`, with
`width = column count - 1` when the column count is above 4 and
`width = column count` otherwise, and height 20. A tile wider than 32
pixels carries a label in a width of `tile width - 10`, chosen as in
FLAME-22.

**TIMELINE-21.** When a sample of an `intervals` track is shown or
described, it is clipped to the selection range: its start is
`max(start, selection start)` and its weight is its weight inside the
selection (SEL-6). Zooming the time view does not clip.

### Time view: mark flags

**TIMELINE-22.** The marks of the view are those with
`start <= tick < end`. Flags are chosen from the left. A mark at column
`x` gets a flag. The next flag goes to the first later mark whose column
is at least `min(x + 8, W)`. Marks in between have no flag. Flags are
therefore at least 8 columns apart, and each stands for the first mark
of its stretch. Marks without a flag stay reachable through the event
list and by stepping.

### Samples and marks in one order

**TIMELINE-23.** The events of a selection are its samples and its marks
merged by position. At equal positions a mark comes before every sample.
Among marks, and among samples, track order is kept. The number of
events is the number of samples in the selection plus the number of
marks in it.

**TIMELINE-24.** The event at a given rank, and the rank of a given
sample or mark, are found by binary search without building the merged
list. A page of `k` rows costs `k` steps after one search.

### What is recomputed when

**TIMELINE-25.** The time view result is cached for one viewport. It is
recomputed in full when any part of the viewport changes: the tick
range, the column count, the top row, the number of rows or the selected
sample. It is discarded when the track or the selection range changes.
Its buffers are reused. Hover changes nothing.

**FLAME-24.** The table lists every trigger.

| Event | Costs | Flame layout | Overview | Time view |
| --- | --- | --- | --- | --- |
| Selection range changes | rebuilt | rebuilt | kept | discarded |
| Active track changes | rebuilt | rebuilt | rebuilt | discarded |
| Flame zoom or pan | kept | kept | kept | kept |
| Time zoom or pan | kept | kept | kept | recomputed |
| Row scroll that changes the integer top row | kept | kept | kept | recomputed when shown |
| Chart width changes | kept | kept | kept | recomputed when shown |
| A sample is selected or deselected | kept | kept | kept | recomputed when shown |
| Hover, focus on another bar | kept | kept | kept | kept |

**FLAME-25.** Rebuilding costs is linear in the samples of the selection
plus all paths and all symbols of the profile, whatever the size of the
selection. Rebuilding the flame layout is linear in the paths with a
nonzero total. Both reuse their buffers.

## Worked examples

### A. Flame layout with a self-cost gap

One aggregate track with unit `samples`. Samples in input order: 12 on
`a`, 2 on `a > a > c`, 8 on `b > c`. Their positions on the track are
`[0, 12)`, `[12, 14)` and `[14, 22)`.

Costs of the whole track, `[0, 22)`:

| Path | Id | Self | Total |
| --- | --- | --- | --- |
| `a` | 1 | 12 | 14 |
| `a > a` | 2 | 0 | 2 |
| `a > a > c` | 3 | 2 | 2 |
| `b` | 4 | 0 | 8 |
| `b > c` | 5 | 8 | 8 |

Rows:

| Row | Bars |
| --- | --- |
| 0 | `a` `[0, 14)`, `b` `[14, 22)` |
| 1 | `a > a` `[0, 2)`, `b > c` `[14, 22)` |
| 2 | `a > a > c` `[0, 2)` |

Row 1 has nothing in `[2, 14)`: that is the self cost of `a` (FLAME-5).
A query of row 1 for `[2, 14)` returns no bar. For `[1, 15)` it returns
both. The representative of `c` is `b > c` at offset 14 (self 8 beats
self 2). Finding each path by FLAME-10 gives the same offsets, for
example `b > c`: `b` has one earlier sibling of total 14, `b > c` has
none, so 14.

On a chart 220 pixels wide showing `[0, 22)`: `a` has left 0 and right
140 and is drawn 139 wide. `b` has left 140, right 220, width 79.
`a > a` has left 0, right 20, width 19 and no label. Zoomed to `a`
(`[0, 14)`) on 1272 pixels: `a` is 1271 wide, `a > a` is 181 wide, and
`b` has left 1272 and right 1272 and is not drawn.

The same track with the selection `[12, 15)`. Only 2 units of
`a > a > c` and 1 unit of `b > c` are inside. Totals: `a` 2, `a > a` 2,
`a > a > c` 2, `b` 1, `b > c` 1. The selection total is 3.

| Row | Bars |
| --- | --- |
| 0 | `a` `[0, 2)`, `b` `[2, 3)` |
| 1 | `a > a` `[0, 2)`, `b > c` `[2, 3)` |
| 2 | `a > a > c` `[0, 2)` |

`a` has no self cost here and still has a bar. The representative of
`c` is now `a > a > c`. With the empty selection `[12, 12)` there are no
rows and no path can be found.

### B. Sibling ties

One `points` track. Paths in interning order: `parent` (1),
`parent > x` (2), `parent > y` (3). Samples: tick 0, weight 4, on
`parent > y`; tick 2, weight 4, on `parent > x`; tick 3, weight 3, on
`parent`.

| Selection | Total | Row 1 | Representative of `x` | Representative of `y` |
| --- | --- | --- | --- | --- |
| `[0, 4)` | 11 | `parent > x` `[0, 4)`, `parent > y` `[4, 8)` | `parent > x` at 0 | `parent > y` at 4 |
| `[0, 2)` | 4 | `parent > y` `[0, 4)` | none | `parent > y` at 0 |
| `[0, 0)` | 0 | empty | none | none |

In the first selection the two children tie at total 4, and the smaller
path id goes left. Rebuilding for `[0, 4)` again after the others gives
the first line again: no state of an earlier selection leaks.

### C. Order, gap and representative in a mixed tree

One `points` track, unit `time`. Six samples at ticks 0 to 5:

| Path | Weight |
| --- | --- |
| `A > B > F` | 10 |
| `C > B > F` | 6 |
| `A > B > F > F` | 4 |
| `A > B > F > G` | 11 |
| `C > F` | 9 |
| `F` | 2 |

The selection total is 42.

| Row | Bars |
| --- | --- |
| 0 | `A` `[0, 25)`, `C` `[25, 40)`, `F` `[40, 42)` |
| 1 | `A > B` `[0, 25)`, `C > F` `[25, 34)`, `C > B` `[34, 40)` |
| 2 | `A > B > F` `[0, 25)`, `C > B > F` `[34, 40)` |
| 3 | `A > B > F > G` `[0, 11)`, `A > B > F > F` `[11, 15)` |

Under `C` the heavier child `C > F` (9) is left of `C > B` (6). Row 3
leaves `[15, 25)` empty: the self cost 10 of `A > B > F`. The
representative of `F` is `A > B > F` (self 10, the largest of 10, 6, 4,
9 and 2). The representative of `B` is `A > B` (both sites have self 0,
total 25 beats 6). The hot list starts with `F` (self 31), so the
initial focus is `A > B > F` at offset 0. Row 0 starts with a bar of
total 25, which is not above `42 * 0.98`, so `common` is 0 and the
initial top row is 0.

### D. Skipping a common prefix

A selection of total 1000 whose rows 0 to 4 start with bars of total
1000, 1000, 990, 985 and 600. Rows 0 to 3 are above 980, row 4 is not.
`common` is 4 and the initial top row is 2.

### E. Bars narrower than a pixel

A row with bars `[0, 4)`, `[4, 7)`, `[7, 9)`, `[9, 19)` and
`[19, 1000)` on a chart 100 pixels wide showing `[0, 1000)`:

| Bar | left | right | Drawn |
| --- | --- | --- | --- |
| `[0, 4)` | 0 | 0 | no |
| `[4, 7)` | 0 | 1 | x 0, width 1 |
| `[7, 9)` | 1 | 1 | no |
| `[9, 19)` | 1 | 2 | x 1, width 1 |
| `[19, 1000)` | 2 | 100 | x 2, width 97 |

### F. Moving an axis

Full range `[0, 1000)`. The same numbers hold with any origin added,
including one that ends at the largest 64-bit value.

| Move (anchor, zoom, pan) | span | N | delta | Shown after | residual after |
| --- | --- | --- | --- | --- | --- |
| start | 1000 | | | `[0, 1000)` | 0 |
| (0.25, 0.4, 0) | 400 | 400 | 150 | `[150, 550)` | 0 |
| (0.5, 1, -0.0005) | 400 | 400 | -0.2 | `[150, 550)` | -0.2 |
| again | 400 | 400 | -0.4 | `[150, 550)` | -0.4 |
| again | 400 | 400 | -0.6 | `[149, 549)` | 0.4 |
| seven more times | 400 | 400 | | `[148, 548)` | about 0 |
| (0, 0.0001, 99) | 1 | 1 | 39600 | `[999, 1000)` | 0 |
| (0.5, 1e20, 0) | 1000 | 1000 | -499.5 | `[0, 1000)` | 0 |

After the first move the unit at position 0.25 is 250, the same unit
that was at position 0.25 before it. The ten small pans of 0.2 units
each add up to 2 units. On the full range of all 64-bit values, the move
(1, 1, 1) leaves the shown range unchanged, and position 1 maps to the
largest value.

Keyboard zoom on `[0, 100)`: (0.5, 0.5, 0) shows `[25, 75)`. A pan of
0.2 then shows `[35, 85)`. Another (0.5, 0.5, 0) gives span 25,
delta 12.5, rounded to 13, so `[48, 73)` with residual -0.5. Then
(0.5, 2, 0) gives delta `0.5 * (25 - 50) - 0.5 = -13` and shows
`[35, 85)` again.

### G. Ruler

The time view shows `[0, 10000000)` (10 ms) on 1272 columns. Assume the
longest label is narrower than 122 pixels, so the spacing is 138 and
there are `floor(1272 / 138) = 9` divisions.

| i | delta | Label | Column |
| --- | --- | --- | --- |
| 0 | 0 | `0 ms` | 0 |
| 1 | 1111111 | `1.111111 ms` | 141 |
| 2 | 2222222 | `2.222222 ms` | 282 |
| 5 | 5555556 | `5.555556 ms` | 706 |
| 9 | 10000000 | `10 ms` | 1272 |

A view of 7 ticks has at most 7 divisions, one per tick.

### H. Amounts

| Unit | n | Text |
| --- | --- | --- |
| time | 999 | `999 ns` |
| time | 1049 | `1.0 us` |
| time | 1050 | `1.1 us` |
| time | 999950 | `1000.0 us` |
| time | 1000000 | `1.00 ms` |
| time | 999999999 | `1000.00 ms` |
| time | 1234567890 | `1.235 s` |
| bytes | 1023 | `1023 B` |
| bytes | 1536 | `1.5 KiB` |
| bytes | 1048575 | `1024.0 KiB` |
| bytes | 1048576 | `1.00 MiB` |
| samples | 1234567 | `1234567` |

### I. Overview bins

A recording of 10 ticks with two tracks. Track `points`: samples at
tick 0 (weight 501), tick 0 (weight 3) and tick 9 (weight 20). Track
`spans`: intervals `[0, 4)` and `[9, 10)`, both on a path of depth 2.
With 5 bins:

| Track | Bins |
| --- | --- |
| `points` | 504, 0, 0, 0, 20 |
| `spans` | 2, 2, 0, 0, 2 |

A recording of 2 ticks with intervals `[0, 1)` at depth 1 and `[1, 2)`
at depth 2 gives `1, 1, 1, 2, 2, 2` with 6 bins and `1, 1, 2, 2, 2` with
5 bins: in the second case the middle bin is touched by both and keeps
the deeper one. An aggregate track with weight 1 at depth 1 and then
weight 1 at depth 2 gives the same bins.

A track with only marks at ticks 0, 0 and 80 in a recording of 81 ticks,
with 660 bins: bin 0 holds 2 and bin `floor(80 * 660 / 81) = 651`
holds 1.

### J. Points in columns

One `points` track. Paths: `f` (P), `f > g` (C), `g` (O). Samples:
index 0 at tick 0 on C (weight 100), index 1 at tick 0 on O (weight 80),
index 2 at tick 8 on C (weight 10).

View `[0, 10)`, 10 columns, top row 0, no selected sample:

- Column 0 holds the group `[0, 2)`. The representative is index
  `0 + floor(2 / 2) = 1`, the sample on O. "grouped" is 1.
- Column 8 holds index 2. All other columns are empty.
- Row 0 has the tiles `(O, 0, 1)` and `(P, 8, 9)`. Row 1 has
  `(C, 8, 9)`. The path at column 0, row 1 is none.

The same view with sample 0 selected: column 0 has representative 0.
Row 0 has `(P, 0, 1)` and `(P, 8, 9)`, two tiles because columns 1 to 7
are empty. Row 1 has `(C, 0, 1)` and `(C, 8, 9)`.

View `[1, 8)` with 1000 columns: no sample is inside, every row is
empty.

View `[0, 10)` with 5 columns and samples at ticks 0, 1, 1, 4 and 9:
column 0 holds the group `[0, 3)` with representative index 1, column 2
holds index 3, column 4 holds index 4, and "grouped" is 2.

### K. Intervals in columns

One `intervals` track. Paths: `f` (P) and `f > g` (C). Samples: `[0, 4)`
on P, `[4, 7)` on C, `[7, 9)` on P, `[11, 12)` on C. View `[2, 12)`,
20 columns, so a tick is two columns wide.

| Columns | Ticks | Representative |
| --- | --- | --- |
| 0 to 3 | 2 to 4 | sample 0 |
| 4 to 9 | 4 to 7 | sample 1 |
| 10 to 13 | 7 to 9 | sample 2 |
| 14 to 17 | 9 to 11 | empty |
| 18 to 19 | 11 to 12 | sample 3 |

Row 0 has the tiles `(P, 0, 14)` and `(P, 18, 20)`: the caller `f`
continues under its callee and breaks at the gap. Row 1 has
`(C, 4, 10)` and `(C, 18, 20)`. "grouped" is 0.

The middle rule. Samples `[0, 2)`, `[3, 4)` and `[6, 9)` in the view
`[0, 10)` with 1 column: the column's middle is scaled position 5. The
first sample that ends above 5 is `[6, 9)`, which starts after 5, so the
middle is in a gap and the representative is the first sample
`[0, 2)`. "grouped" is 2. Had the third sample been `[5, 9)`, it would
be the representative.

Short spans survive. Samples `[0, 100)` and
`[999999990, 1000000000)` in a view of the whole recording with 1272
columns: column 0 holds the first, column 1271 the second, the 1270
columns between are empty, and "grouped" is 0.

### L. Flags

View `[0, 100)` with 100 columns and marks at ticks 0, 3, 7, 8 and 50.
Flags: column 0 (the mark at 0), column 8 (the mark at 8), column 50.
The marks at 3 and 7 have no flag.

### M. Events in one order

A selection with samples at ticks 0, 0, 1 and marks at ticks 0 and 1
lists: mark at 0, sample at 0, sample at 0, mark at 1, sample at 1.

## Old tests mapped to rules

| Old test | File | Rules |
| --- | --- | --- |
| `reusing_the_graph_keeps_tie_order_and_clears_unselected_sites` | `profile/graph.rs` | FLAME-4, 6, 7, 9, 11 |
| `parent_self_cost_leaves_a_gap_on_child_rows` | `profile/graph.rs` | FLAME-5, 6, 7, 8, 9, 10 |
| `functions_include_non_leaves_and_keep_a_navigable_site` | `profile/relations.rs` | FLAME-9, 14 |
| `self_and_inclusive_weights_handle_recursion_and_partial_selection` | `profile/tests.rs` | the costs the layout consumes (COST-2, COST-4, COST-6), selection depth |
| `simultaneous_point_observations_count_once_at_the_boundary` | `profile/tests.rs` | SEL-5 as used by TIMELINE-11 |
| `ranges_use_one_clock_and_never_infer_a_timestamp_from_a_weight` | `profile/tests.rs` | AXIS-2 (domains), TIMELINE-10 |
| `last_representable_tick_is_a_valid_origin` | `profile/tests.rs` | AXIS-1 (a domain of one tick) |
| `zoom_anchors_and_small_pans_survive_large_clock_origins` | `profile/axis.rs` | AXIS-3, 5, 7, 9 |
| `overview_fills_the_full_width_of_short_intervals_and_weights` | `profile/axis.rs` | TIMELINE-2, 4 |
| `overview_preserves_gaps_and_discrete_observations` | `profile/axis.rs` | TIMELINE-3, 4 |
| `marker_only_tracks_open_the_event_list_and_step_coincident_flags` | `explore/tests.rs` | TIMELINE-5 |
| `simultaneous_points_always_draw_and_hit_one_actual_call_path` | `profile/timeline.rs` | TIMELINE-10, 11, 12, 15, 17, 19 |
| `nested_intervals_share_the_caller_without_painting_gaps` | `profile/timeline.rs` | TIMELINE-13, 16, 17, 18 |
| `isolated_short_spans_survive_a_shared_clock_and_keep_empty_columns` | `profile/timeline.rs` | TIMELINE-13, 15, 16 |
| `interval_buckets_keep_all_overlaps_and_count_each_hidden_span_once` | `profile/timeline.rs` | TIMELINE-13, 14, 15 (ranges that end at the largest tick, 1 to 255 columns, with and without a selected sample) |
| `extreme_origin_and_dense_reduction_retain_all_record_indices` | `profile/timeline.rs` | TIMELINE-8, 11 (every sample is in exactly one group) |
| `every_seek_matches_a_stable_merge_with_coincident_times` | `explore/events.rs` | TIMELINE-23, 24 |
| `clock_labels_keep_nanoseconds_on_long_recordings` | `explore/tests.rs` | AXIS-15 |
| `switching_tracks_and_ranges_reuses_timeline_storage_without_stale_hits` | `explore/tests.rs` | TIMELINE-25, FLAME-24 (no heap request on the second pass) |
| `brush_selects_time_and_graph_zoom_preserves_the_denominator` | `explore/tests.rs` | FLAME-13, 17 |
| `clicking_an_interval_caller_inspects_the_clipped_exclusive_leaf` | `explore/tests.rs` | TIMELINE-21 |
| `interval_focus_skips_gaps_and_marker_flags_copy_event_names` | `explore/tests.rs` | TIMELINE-22 (a mark at tick 42 of 100 has its flag at `floor(0.42 * W)`) |

No old test pins FLAME-15, FLAME-18 to FLAME-22, AXIS-13, AXIS-14,
AXIS-16, AXIS-17 or TIMELINE-6. Those rules come from reading the
source.

## Weaknesses and open questions

Each claim names the old file and function it was read from.

Slow, or would not scale:

1. Every new selection rebuilds all costs from scratch.
   `Analysis::rebuild` (`profile/analysis.rs`) clears and refills one
   array sized to every path of the profile and one sized to every
   symbol, sorts every child list and walks the whole cost tree again in
   `Analysis::fold_symbols`, even for a selection of one sample.
   `Explorer::select_range` (`explore.rs`) calls it inside the input
   handler. At the model's limits (4,000,000 samples, 2,000,000 paths)
   this cannot fit an 8.3 ms frame. It is the reason the brush only
   previews a range and applies it on release.
2. `Overview::rebuild` (`profile/axis.rs`) walks every sample of the
   track on the input path at each track switch
   (`Explorer::choose_track`, `explore.rs`).
3. `Timeline::update` (`profile/timeline.rs`) redoes everything when
   any field of the viewport differs. Scrolling by one row or selecting
   a sample redoes the column bucketing, although columns depend only on
   the range and the width.
4. `Timeline::update` walks every run from its leaf up to the top row,
   including the part below the last visible row. A view of deep stacks
   costs up to columns times 1024 steps per recompute while showing 13
   rows.
5. `Graph::locate` (`profile/graph.rs`) sums earlier siblings at every
   level. It is linear in depth times fan-out per lookup. It runs on
   each click in a table and each step in the time view.
6. `Analysis::contributors` (`profile/analysis.rs`) scans every path of
   the selection to list the sites of one function.
7. `relations::functions` (`profile/relations.rs`) sorts all active
   functions by name with string comparisons on the input path, and
   `Rows::order` (`explore/rows.rs`) repeats it after every range
   change while a non-default order is active.
8. `Inverted::new` and `groups` (`profile/relations.rs`) sort every
   sampled site by symbol when the inverted table is first shown for a
   selection.

Imprecise or misleading:

9. Bar positions are not stable. Siblings are ordered by total
   (`Analysis::rebuild`), so the same function sits at a different
   offset in every selection and two ranges cannot be compared by eye.
   There is no alphabetical or otherwise stable order.
10. Dense rows show an arbitrary sample of names. `Explorer::chart`
    (`explore/chart.rs`) draws only the bar that crosses each half-pixel
    boundary and reports nothing about what it left out. Narrow bars
    cannot be hovered or clicked.
11. Every drawn bar loses one pixel to the gap (`Explorer::chart`). A
    two-pixel bar draws one pixel. Many small bars look smaller, in sum,
    than one large bar of the same weight.
12. The representative of a dense column of points is the middle index
    (`Timeline::points`, `profile/timeline.rs`). It ignores weight and
    how common a stack is. Because groups depend on the range start, a
    small pan regroups the samples and the picture can change (inferred
    from the formula, not observed).
13. A point sample is one column wide at every zoom (`Timeline::points`,
    `Explorer::clock_chart` in `explore/time.rs`). This is honest about
    what was measured, and at deep zoom it leaves one-pixel slivers
    without labels that are hard to see and to hit.
14. An interval that overlaps a column by any amount fills the whole
    column (`Timeline::intervals`). A column holding many short spans
    with gaps between them is drawn solid. Only the total "grouped"
    count hints at it.
15. A caller's tile merges across adjacent runs with the same path
    (`Timeline::update`). Two separate calls of one function that follow
    each other look like one call. The old model keeps only exclusive
    segments, so the call boundary is not known (see the open question
    in `model.md`).
16. The overview mixes three meanings (`Overview::rebuild`): summed
    weight for points, maximum stack depth for intervals, mark counts
    for a track with only marks. For intervals a bin that is busy for
    1% of its time looks like a bin that is busy throughout. Marks are
    invisible as soon as the track has samples. The 4% floor
    (`Explorer::histogram`, `explore/paint.rs`) inflates small bins, and
    the histogram has no scale.
17. Ruler divisions are not round (`Explorer::ruler`,
    `explore/time.rs`). Labels such as `5.555556 ms` are hard to read
    and compare. Timestamps are always in milliseconds
    (`time::timestamp`), while durations switch units
    (`amount`, `explore.rs`).
18. `amount` chooses the unit before rounding, so it prints
    `1000.00 ms` and `1024.0 KiB`. One decimal for microseconds hides
    up to 50 ns.
19. The share formula of AXIS-17 (`percent`, `explore.rs`) is not the
    one of the text summary (`output-summary.md`, SUMMARY-25). The two
    can differ in the last digit. The charter asks for one answer.
20. Window widths pass through 64-bit floating point in `Axis::move_by`
    and `fraction` (`profile/axis.rs`). Widths above 2^53 units lose
    integer precision. Pixel positions are narrowed to 32-bit floating
    point in `Explorer::chart`.
21. The weight axis has no ruler. The only scale is the text
    `Width {amount}` in the chart header (`Explorer::chart_header`,
    `explore/chart.rs`).
22. The time view cannot zoom out past the selection range, because its
    axis is created from it (`Selection::reset`, `explore.rs`). Seeing
    context means resetting the selection, which discards the costs.
23. The representative of a function that is mostly a caller is the site
    with the largest total among sites with no self cost
    (`Graph::rebuild`). Going to such a function lands on one site and
    nothing says there are others.

What a developer deep into performance work would miss:

24. No inverted flame graph. `Graph` lays out callers above callees
    only. The inverted view exists as a table (`Inverted`,
    `profile/relations.rs`).
25. No sandwich view: no layout that merges all callers and all callees
    of one function.
26. No differential layout of two selections or two recordings.
27. No filter and no search. `Analysis` and `Graph` take no predicate.
    The report code has a query type (`evidence::Query`,
    `evidence.rs`), and the viewer always passes none
    (`Explorer::evidence`, `explore.rs`).
28. No grouping: not by module, not by function across paths, no
    collapsing of recursion. The old symbol has no module to group by.
29. No lanes. `Timeline` takes one track. Nothing draws two threads on
    one clock.
30. No density in the time view: no heat, no utilization, no use of
    thread CPU deltas (TRACK-8) anywhere in the charts.
31. Marks have no labels on the chart, no duration, and at most one
    flag per 8 columns (`Timeline::update`).
32. No placeholder for what culling removed, such as an "N more" box.

Looks accidental:

33. `Overview::rebuild` treats an aggregate track like intervals and
    plots stack depth over cumulative weight in input order. That
    picture has no meaning for a folded-stacks file.
34. Magic numbers without stated reasons: 0.98 and 2 in the common
    prefix (`Selection::reset`), 8 columns between flags, 8 bars before
    the skip of FLAME-21, 32 pixels for a label, 6.4 pixels per byte
    (`chart_label`, `explore/chart.rs`), 138 pixels between ruler
    labels, 660 bins, the 4% floor.
35. `chart_label` estimates width from the byte length. A name in a
    script with multi-byte characters is shortened although it would
    fit.
36. The gap rule differs between the charts: flame bars always lose one
    pixel, time tiles only when wider than 4 columns
    (`Explorer::clock_chart`).
37. The reset of the zoom sets the top row to 0 (`Explorer::action`,
    `explore/input.rs`), not to the initial top row of FLAME-15.

Open questions:

- A selection can now name several tracks (SEL-8) without order or
  disjointness. The time view rules assume one sorted list of samples.
  Should several tracks be lanes, or one merged list?
- Should the order of siblings be a choice (by total, by name, by first
  appearance), so that positions can stay stable across selections?
- Should a dense column show the heaviest or the most common stack, and
  should it show how much it hides?
- Can a point sample get a minimum hit size at deep zoom without
  implying a duration (charter principle 1)?
- For a filtered selection, which total is the denominator of AXIS-17
  (FILT-2)?
- Should the overview of an intervals track show the busy fraction of
  each bin instead of the depth?
- Should ruler steps be round (1, 2, 5 times a power of ten) with a
  unit that adapts to the span?
- Can costs be computed incrementally, for example from prefix sums per
  path, so that a range can be previewed while it is dragged?

## Changes in the rewrite

The rules above record the old behavior. `ev-profile` keeps them except
where a rule below says otherwise. These rules win. The rewrite is done
in parts: this section covers the axis (`ev_profile::axis`) and the
flame layout (`ev_profile::flame`). The time view and the overview
follow.

What each module keeps as written: AXIS-1 and AXIS-3 to AXIS-9, AXIS-11,
FLAME-1 to FLAME-14, FLAME-16, FLAME-17, FLAME-23 to FLAME-25. AXIS-2,
AXIS-10, AXIS-12 and the camera rules belong to the viewer and are not
in the library.

- **AXIS-18** Replaces the floating point of FLAME-18. The pixel edge of
  a unit `u`, where the shown range `[start, end)` fills `W` columns, is
  `floor(((u - start) * 2W + S) / 2S)` with `S = end - start`, in wide
  integers: the position times the width, rounded half up. A unit left
  of the range has edge 0 and one right of it has edge `W`. Two bars
  that meet at a unit share the edge, at any distance from zero and for
  any width of the range (answers weakness 20 for the edges).
- **AXIS-19** The inverse: the first unit whose edge is at or right of
  edge `e` is `start + min(ceil((2eS - S) / 2W), S)`, and `start` when
  `W` is 0. Culling uses it to find the next bar worth drawing.
- **AXIS-20** Replaces AXIS-13 and AXIS-15 (weakness 17). A ruler takes
  the shown ticks and the largest number of divisions that fit, which
  the viewer derives from the width of a label.
  - The step is the smallest of 1, 2 or 5 times a power of ten
    nanoseconds for which `floor(S / step)` is below that number. So
    there are never more divisions than asked for.
  - The divisions are the multiples of the step in the shown range, on
    the recording clock. They do not move when the view pans: a
    division is at a time, not at a fraction of the window.
  - All labels of a ruler share one unit: the largest of `s`, `ms`,
    `us`, `ns` that the last shown tick reaches. They share the number
    of decimals too: as many as the step needs in that unit, and no
    more. A label is the tick in that unit, cut (not rounded: a
    division is a multiple of the step, so nothing is lost) to those
    decimals, a space and the unit.

  | Shown | At most | Step | Labels |
  | --- | --- | --- | --- |
  | `[0, 10 ms)` | 9 | 2 ms | `0 ms`, `2 ms`, `4 ms`, `6 ms`, `8 ms` |
  | `[30.0717 s, 30.0724 s)` | 5 | 200 us | `30.0718 s`, `30.0720 s`, `30.0722 s` |
  | `[0, 750 ns)` | 4 | 200 ns | `0 ns`, `200 ns`, `400 ns`, `600 ns` |
  | `[500 ns, 2500 ns)` | 3 | 1 us | `1 us`, `2 us` |

  AXIS-14 (which labels are drawn) and AXIS-16, AXIS-17 (amounts and
  shares) are not in the library yet. The viewer will print amounts and
  shares as the command line does (`cli.md`, TEXT-4, TEXT-5), which
  answers weaknesses 18 and 19.
- **FLAME-26** Replaces FLAME-18 to FLAME-21. For a row, a shown range
  and a width of `W` columns, the bars to draw are found from left to
  right. A bar covers the columns from the edge of its offset to the
  edge of its end (AXIS-18).
  - A bar whose two edges differ is drawn over those columns. Drawn
    bars never overlap, lie inside `[0, W)`, and there are at most `W`
    of them.
  - A bar whose two edges are equal is not drawn. It is counted: every
    drawn bar carries the number of bars hidden between it and the
    drawn bar before it, and the row reports the number hidden after
    its last drawn bar. Nothing is left out without a number (answers
    weaknesses 10 and 32). Hidden bars that share an edge add up to
    less than a column.
  - After a hidden bar, the next candidate is the first bar that ends
    at or after the first unit of the next edge (AXIS-19). It is found
    by bisection, so the work follows the bars drawn and not the bars
    in the row, and the result is the one a walk over every bar gives.
  - The gap of one pixel between neighbors (FLAME-20) is the painter's
    choice and not part of this rule (weaknesses 11 and 36).

  Worked example E gives: `[4, 7)` on column 0 with 1 hidden before it,
  `[9, 19)` on column 1 with 1 hidden before it, `[19, 1000)` on columns
  2 to 99.
- **FLAME-27** Replaces the method of FLAME-10 (weakness 5). The bar of
  a path is found from its outermost caller inward: the bars under a
  bar's span on the next row are its children, found by bisection, and
  the one of the wanted path is picked among them. The result is the
  same bar.
- **FLAME-28** FLAME-15 compares in integers: a row counts as shared
  when `total of its first bar * 100 > selection total * 98`.
- **FLAME-29** FLAME-22 is split. The library gives the short form of a
  name (steps 2 and 3). Whether a text fits is measured by the viewer
  with the font, not estimated from bytes (weakness 35).

Still open for the flame graph: a stable order of siblings (9), an
inverted graph (24), a sandwich (25), a differential layout (26), and
grouping (28).
