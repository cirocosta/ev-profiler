# The old interactive viewer

This spec records what the old profiler's window did. It is the input
for designing the new viewer, not a design to copy. The charter decides
what the new viewer must be: ev-ui widgets for chrome, tables and text,
custom components for the flame graph and the timeline, and every pan,
zoom, scroll and hover frame inside 8.3 ms.

The old window has two unrelated viewers. The **stack viewer** shows one
stack profile (the old code calls it "explorer"). The **frame view**
shows the profiler's own frame log, live or replayed. A window shows one
of them for its whole life.

Sources in the old crate: `src/explore.rs`, everything under
`src/explore/`, `src/view.rs`, `src/canvas.rs`, `src/open.rs`, and for
scheduling `src/main.rs` and `src/native.rs`.

Related specs: `flame-timeline.md` (every computation behind the charts:
axes, flame layout, time view columns, formats; cited below as AXIS,
FLAME and TIMELINE rules), `model.md` (selections, costs, callers),
`cli-old.md` (which arguments open which view), `frames-old.md` (the
frame log and the viewer benchmark), `output-report.md` (screenshots).

## How to read this file

Rules VIEW-1 to VIEW-106 state behavior a user can see or measure. They
are written in the old model's words where the window shows them
(`detail`, "markers", "observations"). Side effects of how the old code
was written are collected in "Implementation accidents" (VIEW-107 to
VIEW-124). They are listed so that nobody mistakes them for intent.

Words:

| Word | Meaning |
| --- | --- |
| selection | The active track and a half-open range on it. Every aggregate comes from it. |
| focus | The one path the user is inspecting, with the sampled leaf it was reached from. |
| bar | A box of the flame graph (FLAME-2). |
| tile | A box of the time view (TIMELINE-17). |
| representative bar | The bar that stands for a function (FLAME-9). |
| band | A chart row, 21 logical pixels high. |
| marker | A mark of the model (TRACK-7). The old window says "marker" and "flag". |
| consumed | An input event the viewer acted on. Only a consumed event causes a repaint. |

All sizes are logical pixels. Colors are hexadecimal RGB.

## 1. Opening a recording

**VIEW-1.** The viewer exists on macOS only. On other systems the old
tool prints the text summary instead of opening a window
(`output-summary.md`, SUMMARY-2).

**VIEW-2.** One process opens one recording. The file is read and
decoded completely before the window appears. A file that cannot be
decoded gives an error message and no window. There is no progress
display while loading.

**VIEW-3.** The window never changes its recording. There is no open
dialog, no drop target, no reload, no watching of the file, no list of
recent files and no second window. To see another file the user starts
the tool again.

**VIEW-4.** A stack profile opens the stack viewer. The initial track is
the track or track list given on the command line, otherwise the default
track (`output-summary.md`, SUMMARY-7 to SUMMARY-9). The initial range
is the range given on the command line, clipped to the recording,
otherwise the whole domain of the track (SUMMARY-10, SUMMARY-11). An
invalid track or range fails before the window opens.

**VIEW-5.** The stack viewer opens on the flame graph. With the old flag
`--timeline` it opens on the time view. On a track without timestamps
that flag fails with `this profile contains weights without timestamps`.

**VIEW-6.** A frame log first prints its text statistics to standard
output (`frames-old.md`, section 11.1) and then opens the frame view in
replay. With a baseline log, the baseline's summary is pinned
(VIEW-106). The old flag `--live` opens the frame view on the tool's own
frames.

**VIEW-7.** The window is titled `Profiler`. It opens at 1320 by 820 and
cannot be made smaller than 960 by 680. It has one dark color scheme.

**VIEW-8.** The stack viewer shows the last component of the file path
as the recording's name. It shows no directory.

**VIEW-9.** A screenshot is one frame of the same view, drawn off
screen at the default window size and at scale 2, and written as a new
PNG file. It never overwrites. The stack viewer's screenshot shows the
state right after opening: the given track, range and chart, no hover.

## 2. Stack viewer: layout

**VIEW-10.** The stack viewer is one fixed arrangement of six regions.
The user cannot resize, hide or rearrange them. With `W` and `H` the
window size:

| Region | x | y | Width | Height |
| --- | --- | --- | --- | --- |
| Header | 0 | 0 | `W` | 52 |
| Overview | 20 | 67 | `W - 40` | 46 |
| Selection line | 20 | baseline 134 | | |
| Chart header | 20 | 147 | | 26 |
| Chart | 20 | 177 | `W - 48` | `rows * 21` |
| Table | 0 | `chart bottom + 10` | `W - side` | `H - that y - 28` |
| Details | `W - side` | same as table | `side` | same as table |
| Footer | 0 | `H - 28` | `W` | 28 |

- `rows = max(round((H * 0.55 - 167) / 21), 5)`.
- `side = clamp(W * 0.32, 304, 540)`.
- The track menu, when open, is at `x = W - 466`, `y = 45`, 446 wide
  and at most `min(H - 90, 422)` high.

**VIEW-11.** What fits follows from the layout.

| Quantity | Formula | At 1320 by 820 | At 960 by 680 |
| --- | --- | --- | --- |
| Chart columns | `W - 48` | 1272 | 912 |
| Chart rows, flame graph | `rows` | 14 | 10 |
| Chart rows, time view | `rows - 1` (the first band is the ruler) | 13 | 9 |
| Table rows | `max(floor((table height - 66) / 25), 1)` | 9 | 7 |
| Call stack rows in Details | `max(floor((table height - 172) / 22), 1)` | 6 | 3 |
| Track menu rows | `max(floor((menu height - 52) / 30), 1)` | 12 | 12 |

**VIEW-12.** What each region shows:

| Region | Content |
| --- | --- |
| Header | The input format, the file name, and the track button. |
| Overview | A histogram of the whole active track and the brush that sets the selection range. |
| Selection line | The range, counts and weight of the selection, and the `All data` button. |
| Chart header | The chart switch, the depth, the shown width, the zoom ratio and the chart buttons. |
| Chart | The flame graph or the time view of the selection. |
| Table | One of four lists of the selection: functions, call tree, inverted tree, events. |
| Details | The focused function and path, and the call stack of the focused leaf. Or the selected marker. |
| Footer | A line of key hints, the import notes and the kind of the track. |

## 3. Stack viewer: state and how it flows

**VIEW-13.** The viewer holds this state.

| State | Values | Survives a range change | Survives a track change |
| --- | --- | --- | --- |
| Active track | index | yes | - |
| Selection range | half-open range on the track's domain | - | yes between timed tracks, otherwise reset to the new domain |
| Chart | flame graph or time view | yes | yes, except VIEW-16 |
| Preferred table | functions, call tree, inverted, events | yes | yes |
| Function order | self, total or name, and reversed or not | yes | yes |
| Focus | a bar and a leaf path, or none | no, reset to FLAME-14 | no |
| Selected sample | index, or none | no | no |
| Selected marker | index, or none | no | no |
| Flame camera | shown weight range | no, reset to full | no |
| Time camera | shown tick range | no, reset to the new range | no |
| Top row | one value shared by both charts | no, reset to FLAME-15 | no |
| Camera history | up to 64 earlier flame cameras | no, cleared | no |
| Table scroll, open function, expanded tree rows, expanded inverted rows | | no | no |
| Call stack scroll | rows | no | no |
| Brush in progress, open track menu, pointer position | | cleared | cleared |

**VIEW-14.** Every aggregate on screen comes from the one selection:
the flame graph, the four tables, the numbers in Details, the selection
line and every tooltip share the same costs and the same total. The
overview is the exception: it always shows the whole track.

**VIEW-15.** Changing the selection range does all of the following in
the same input event: cancels a brush, clears the camera history,
recomputes the costs and the flame layout, and resets the state marked
"no" in VIEW-13. The function order is kept and applied again. The
preferred table is shown again if the track supports it (VIEW-16).

**VIEW-16.** Some tracks cannot show everything.

| Track | Flame graph | Time view | Functions, call tree, inverted | Events |
| --- | --- | --- | --- | --- |
| timed, with samples | yes | yes | yes | yes |
| aggregate | yes | no | yes | no |
| timed, markers only | no | yes | no | yes |

Arriving on an aggregate track forces the flame graph. Arriving on a
markers-only track forces the time view and the events table. When the
preferred table is events and the track is aggregate, the function list
is shown. A forced table does not change the preferred table, so the
user's choice returns on the next track that supports it. A forced chart
stays.

**VIEW-17.** Focus and the two "selected" states exclude each other
this way. Selecting a marker clears the focus and the selected sample.
Selecting a sample clears the marker and sets the focus to the sample's
path. Selecting a bar or a table row clears both the sample and the
marker.

**VIEW-18.** The focus is set from any pane and shown in every pane.

```mermaid
flowchart LR
    brush[Overview brush] --> sel[Selection: track and range]
    track[Track menu] --> sel
    sel --> costs[Costs]
    costs --> flame[Flame graph]
    costs --> tables[Tables]
    costs --> details[Details]
    sel --> time[Time view]
    flame -- click --> focus[Focus]
    tables -- click --> focus
    details -- click a caller --> focus
    time -- click --> focus
    focus --> flame
    focus --> time
    focus --> tables
    focus --> details
    time -- Enter --> sel
```

| Pane | How it shows the focus |
| --- | --- |
| Flame graph | The focused bar has a 2 pixel light outline. Every other bar of the same function has a 1 pixel pale outline. |
| Time view | Every tile of the focused path has a 1.5 pixel light outline. Other paths of the same function are not marked. |
| Function list | The row of the focused function is highlighted. |
| Call tree, function sites | The row of the focused path is highlighted, if it is visible. |
| Inverted tree | The row whose caller path and leaf both match the focus is highlighted. |
| Details | The function, its costs, and the call stack of the focus's leaf with the focused frame in the brighter color. |

**VIEW-19.** Setting the focus does not scroll any pane to it, with
three exceptions. Switching to the call tree expands the ancestors of
the focused path and centers it (VIEW-58). Selecting a sample scrolls
the chart rows so the sample's path is visible (VIEW-46) and scrolls the
events table to the sample if that table is shown. Zooming to a bar sets
the top row (FLAME-17).

## 4. Header and track menu

**VIEW-20.** The header shows, from the left: a badge with the source
label of the input format (`output-summary.md`), the file name in bold,
truncated to the space left, and at the right the track button.

**VIEW-21.** The track button is `clamp(W * 0.31, 300, 448)` wide. It
shows `{n}/{N}` (the 1-based number of the active track and the track
count), the track's name, and a chevron. Clicking it opens or closes the
track menu. So does the `T` key.

**VIEW-22.** The track menu is a modal list over a dimmed window. Its
title is `Tracks` and its right caption is `observations / weight`. Each
row shows the track number, the name, a count and a value. For a track
with samples the count is its sample count and the value is its total as
an amount (AXIS-16). For a track with only markers the count is its
marker count and the value is the word `markers`. The active track's row
is highlighted.

**VIEW-23.** The menu opens scrolled so the active track is near the
middle: the first row is `active index - floor(visible rows / 2)`, not
below 0. The wheel scrolls it by `dy / 30` rows. A scrollbar shows the
position.

**VIEW-24.** Clicking a row makes that track active and closes the menu.
Clicking anywhere else closes it. Escape closes it. Losing window focus
closes it. While it is open no other target reacts to the pointer, no
tooltip is shown, and pinch does nothing.

**VIEW-25.** `[` makes the previous track active and `]` the next. They
stop at the first and last track.

**VIEW-26.** Making another track active recomputes the overview for
it. The selection range is kept when both the old and the new track are
timed, even if the new track has nothing in that range. Otherwise the
range becomes the new track's whole domain. Then VIEW-15 applies.
Choosing the track that is already active only closes the menu.

## 5. Overview and brush

**VIEW-27.** The overview draws the histogram of TIMELINE-1 to
TIMELINE-6 across the track's domain, with nine unlabeled vertical lines
at tenths. The part outside the selection range is darkened. The range
has a blue tint, a blue outline at least 2 pixels wide, and a handle (a
5 pixel wide rounded bar) at each end.

**VIEW-28.** Pressing the left button in the overview starts a brush.
What is grabbed depends on where the press lands. With `left` and
`right` the pixel positions of the current range and `center` their
midpoint:

| Order | Condition | Grab |
| --- | --- | --- |
| 1 | the range is not the whole domain and `abs(x - center) <= 3` | move |
| 2 | `x <= center` and `abs(x - left) <= 8` | start edge |
| 3 | `x > center` and `abs(x - right) <= 8` | end edge |
| 4 | the range is not the whole domain and `left <= x < right` | move |
| 5 | otherwise | new range |

A range one pixel wide still offers all three grabs.

**VIEW-29.** The press position and each later pointer position are
converted to units by AXIS-10 and AXIS-9 over the domain. With `d` the
signed difference between the current and the pressed unit:

| Grab | Previewed range |
| --- | --- |
| start edge | `[clamp(start + d, domain start, end - 1), end)` |
| end edge | `[start, clamp(end + d, start + 1, domain end))` |
| move | the same width, with the start clamped to `[domain start, domain end - width]` |
| new range | from the smaller to the larger of the pressed and the current unit |

The pointer may leave the overview and the window. Positions are
clamped.

**VIEW-30.** While the button is down, only the overview and the
selection line follow the brush. The line shows the previewed bounds and
`Release to apply     Esc to cancel`. The chart, tables and numbers keep
showing the old selection.

**VIEW-31.** Releasing the button applies the previewed range if it is
not empty and differs from the selection range. A press and release at
the same position with a "new range" grab changes nothing. Escape, or
losing window focus, cancels the brush.

**VIEW-32.** On an aggregate track the brush selects a range of
cumulative weight in input order, with the same rules.

**VIEW-33.** The selection line shows, from the left:

1. The range as `{start} - {end}`: timestamps (AXIS-15) on a timed
   track, amounts (AXIS-16) on an aggregate track.
2. `{n} markers`, when the track has no samples or the selection holds
   markers.
3. For a track with samples: `{n} {kind word}` with the words of
   `output-summary.md` (SUMMARY-16), then the selection total as an
   amount, then a description: `sample weight` for a points track in
   time units, `recorded time` for an aggregate track in time units,
   `active time` for an intervals track, otherwise `bytes`, `samples` or
   `count`.
4. At the right, the button `All data`, and left of it a hint when it
   fits: `Drag to select a range` for a full range,
   `Drag center or edges` otherwise.

**VIEW-34.** `All data` sets the selection range to the whole domain.
When the range already is the whole domain it resets the zoom of the
shown chart instead (VIEW-41).

## 6. Chart header and controls

**VIEW-35.** The chart switch shows `Flame graph` and `Stack chart`,
each only when the track supports it (VIEW-16). The shown chart is
underlined. Clicking a name shows that chart. The `G` key toggles.

**VIEW-36.** Right of the switch the header shows: `{depth} levels`,
with the selection depth, or `Markers` for a markers-only track. Then
`Width` and the shown width of the weight axis as an amount in the
track's unit (flame graph), or `Span` and the shown width of the time
axis as a time amount (time view). Then the zoom ratio (AXIS-11). In the
time view, when samples are hidden, `{n} grouped` follows
(TIMELINE-15).

**VIEW-37.** Buttons sit at the right end, in this order from the
right.

| Chart | Buttons | Hidden when |
| --- | --- | --- |
| Flame graph | `Fit`, `+`, `-`, `Focus`, `Back` | `Back`: the camera history is empty |
| Time view | `Fit`, `+`, `-`, `Next`, `Prev`, `Use range` | `Next` and `Prev`: the selection has no samples and no markers. `Use range`: the shown time range equals the selection range |

**VIEW-38.** `+` (keys `+` and `=`) halves the shown width around its
center: AXIS-5 with anchor 0.5, zoom 0.5, pan 0. `-` (key `-`) doubles
it: zoom 2. They act on the axis of the shown chart.

**VIEW-39.** `Focus` (key Enter in the flame graph) zooms the flame
graph to the focused bar (FLAME-17). When the bar's span differs from
the shown range, the camera before the zoom (shown range, top row,
focus) is pushed on the camera history. The history holds 64 cameras.
The oldest is dropped.

**VIEW-40.** `Back` pops the last camera and restores its shown range,
top row and focus. It clears the selected sample and marker. With an
empty history it shows the full weight range.

**VIEW-41.** `Fit` (key `0`) shows the full range of the shown chart's
axis and sets the top row to 0. In the flame graph it also clears the
camera history.

**VIEW-42.** `Use range` (key Enter in the time view) sets the selection
range to the shown time range. This is the only way to set a range more
finely than the overview's pixels allow.

**VIEW-43.** `Next` and `Prev` (keys Right and Left in the time view)
step through what was recorded.

- When the events table is shown, or a marker is selected, or the
  selection has no samples: step through events in the order of
  TIMELINE-23. With nothing selected the first step goes to the event at
  the first visible row of the events table.
- Otherwise step through samples only. With no sample selected, `Next`
  goes to the first sample inside the shown time range and `Prev` to the
  last one inside it.

Steps stop at the first and last item of the selection. A step selects
the item as a single click would (VIEW-46). On an intervals track a
step moves from one exclusive span to the next and skips the gaps.

## 7. Flame graph

**VIEW-44.** The flame graph draws the visible rows of the layout
(FLAME-18 to FLAME-23) with the root side at the top and callees below.
Each bar is filled with the color of its function (VIEW-78). Labels are
dark text. An empty selection shows
`No stack samples in this range`. A thin scrollbar right of the chart
shows the top row within the selection depth.

**VIEW-45.** In the flame graph:

| Input | Effect |
| --- | --- |
| Pointer over a bar | The bar turns white. A tooltip appears (VIEW-76). |
| Click a bar | The bar becomes the focus, with itself as the leaf. |
| Double-click a bar | The same, then zoom to it (VIEW-39). |
| Click or drag on empty chart | Nothing. |

Zoom, pan and row scroll are in section 12.

## 8. Time view

**VIEW-46.** The time view draws the tiles of TIMELINE-17 below a ruler
band (AXIS-13, AXIS-14). Callers are above callees. Tiles are filled
with the color of their function and labeled like bars (TIMELINE-20).

| Input | Effect |
| --- | --- |
| Pointer in the chart | A vertical hairline follows the pointer. |
| Pointer over a tile | The tile turns white. A tooltip appears (VIEW-77). |
| Click a tile | The representative sample of that column is selected (TIMELINE-12, TIMELINE-14). The focus becomes the path of the clicked row on a points track, and the sample's own leaf path on an intervals track. The selected sample then becomes the representative of its column. |
| Double-click a tile | The same, then zoom the time axis: on an intervals track to exactly the sample's span inside the selection, on a points track to a quarter of the shown width centered on the sample. |
| Click a flag | The marker is selected. |
| Double-click a flag | The same, then zoom to a quarter of the shown width centered on the marker. |

Selecting a sample or marker that is outside the shown time range moves
the range, keeping its width, so the item is at its center, clamped to
the selection range. Selecting a sample scrolls the rows only when its
path's row is not visible: the top row becomes
`path depth - visible rows`, not below 0.

**VIEW-47.** The selected sample or marker is shown as a light vertical
line with a small cap at its tick, when the tick is in the shown range.
Flags are orange. A hovered or selected flag is white.

**VIEW-48.** When the shown range holds no sample, the chart says
`No observations in this time window`, or
`Select a flag on the time ruler to inspect an event` when it holds
markers.

**VIEW-49.** There is no way to select a time range by dragging in the
time view. The user zooms and pans until the wanted range is shown and
then uses VIEW-42.

## 9. Tables

**VIEW-50.** The table pane has up to four tabs: `Function list`,
`Call tree`, `Inverted`, `Events`, each only when the track supports it
(VIEW-16). Clicking a tab shows it and makes it the preferred table.
Showing `Events` also switches the chart to the time view. There is no
key for tabs. The right end of the tab row describes the list:
`{n} functions`, `{n} paths shown`, or
`{n} readings    {m} markers`, or `{m} markers` alone.

**VIEW-51.** The first three tables share these columns.

| Column | Function list | Call tree | Inverted |
| --- | --- | --- | --- |
| Name heading | `Function` | `Function` | `Leaf / caller` |
| Name cell | disclosure arrow if any, color swatch, name, truncated | the same, indented 15 pixels per level | the same, indented 15 pixels per level |
| Self heading | `Self` | `Self` | `Leaf self` |
| Self cell | the function's self cost | the path's self cost | the row's weight on a first-level row, `-` on deeper rows |
| Meter | a bar `floor(table width * 0.102)` wide, filled to the share | | |
| Total heading | `Total` | `Total` | `Attributed` |
| Total cell | the function's total | the path's total | the row's weight (CALL-2) |
| Share heading | `Self %`, or `Total %` when ordered by total | `Total %` | `Share` |
| Share cell | self or total as a share of the selection total (AXIS-17) | total share | weight share |
| Note | `#{rank}`, the 1-based position in the current order | `d{depth of the path}` | `d{level}`, 0 for a leaf row |

Costs are amounts (AXIS-16). The indent stops growing at
`max(self column x - 250, 0)`.

**VIEW-52.** The function list holds every function with a nonzero
total, in the default order of COST-7. Clicking the `Function`, `Self`
or `Total` heading orders by name, self or total (COST-9). Clicking the
heading of the current order reverses the list. Clicking another heading
starts in its natural order: self and total largest first, name
ascending. The active heading is green with an arrow. The order applies
to the function list only. The other tables cannot be ordered.

**VIEW-53.** Clicking a function row focuses the function's
representative bar (FLAME-9). Double-clicking also switches to the flame
graph and zooms to it.

**VIEW-54.** A function row has a disclosure arrow when its
representative bar's path has less self cost than the function, that
is, when more than one path contributes self cost. Opening it lists
those paths under the row, largest self first, then largest total, then
path id. Each such row reads `via` followed by the callers from the
nearest one outward, separated by `<`, as far as the width allows, or
`(root)` when the function has no caller. It shows the path's own costs.
Clicking it focuses that exact path. Only one function is open at a
time.

**VIEW-55.** The call tree starts with the children of the root in the
order of COST-4. A row with children has a disclosure arrow. Opening
inserts the children below it. Closing removes the whole subtree.
Clicking a row focuses that path.

**VIEW-56.** The inverted tree follows CALL-1 to CALL-5. A row can be
opened one level at a time. Clicking a row focuses the caller's concrete
path with the leaf that contributes most to the row (largest self, then
largest total, then smallest path id). Details then shows that leaf's
whole call stack with the caller's frame highlighted.

**VIEW-57.** The expanded rows of the call tree and of the inverted tree
are kept while the user switches tabs. They are lost when the selection
changes (VIEW-15).

**VIEW-58.** Switching to the call tree while a path is focused opens
every ancestor of that path and scrolls so the path's row is
`floor(visible rows / 2)` rows from the top. Rows already open stay
open.

**VIEW-59.** The events table lists the samples and markers of the
selection in the order of TIMELINE-23. It exists for timed tracks only.

| Column | Sample | Marker |
| --- | --- | --- |
| `Timestamp`, or `Start in range` on an intervals track | the tick, clipped to the selection start (TIMELINE-21) | the tick |
| `Type` | `Sample`, or `Span` on an intervals track, with the function's color | `Marker`, in orange |
| `Name` | the name of the leaf function | the name of the marker |
| `Weight`, or `Duration in range` on an intervals track | the weight inside the selection, as an amount | empty |
| Note | `#{n}`, the 1-based index of the sample in the whole track | `#{n}`, the 1-based index of the marker in the whole track |

Clicking a row selects the sample or marker as in VIEW-46 and switches
the chart to the time view. Double-clicking zooms as there.

**VIEW-60.** Every table scrolls by the wheel, `dy / 25` rows per event,
and shows a thin scrollbar. Only whole rows are drawn. A hovered row is
lighter. The focused or selected row has the selection color. Every
scrollbar in the window is an indicator only. None can be dragged or
clicked.

## 10. Details

**VIEW-61.** With a marker selected, Details shows `Event`, the
marker's timestamp, its name in bold and its `detail`, and a `Copy`
button.

**VIEW-62.** With no focus and no marker, Details shows
`Select a function to inspect its callers.`, or
`Select a marker to see its details.` when the selection holds markers
and no samples.

**VIEW-63.** With a focus, Details shows:

1. The title `Details`, the timestamp of the selected sample if there is
   one, and a `Copy` button.
2. A color bar, the function's name in bold, and under it the
   function's `detail`, or the track's name when the `detail` is empty.
3. Two lines of costs with the columns `Self` and `Total`: `Function`
   (the function's costs in the selection) and `This path` (the costs of
   the focused path).
4. `Call stack`, the visible rows as `{first}-{last} / {depth}`, and a
   `Copy stack` button.
5. The frames of the focus's leaf path, the leaf first and the
   outermost caller last, one per 22 pixel row. The focused frame is in
   the bright text color, the others are muted.

**VIEW-64.** Clicking a frame of the call stack focuses that ancestor's
path and keeps the leaf, so the list stays and the highlight moves.
Double-clicking also zooms the flame graph to it.

**VIEW-65.** For a focus set by clicking a bar, the leaf is the bar's
own path. The call stack then lists the bar and its callers. It never
lists callees.

**VIEW-66.** The call stack scrolls by the wheel, `dy / 22` rows per
event.

**VIEW-67.** `Copy` (and Cmd+C or Ctrl+C) puts the focused function's
name on the clipboard, followed by a line break and its `detail` when
that is not empty. With a marker selected it copies the marker's name
and `detail` the same way. The copied text is never truncated.

**VIEW-68.** `Copy stack` puts the call stack on the clipboard: one
line per frame, the leaf first. A line is the name, then two spaces and
the `detail` when it is not empty. Lines are joined by line breaks with
none at the end.

## 11. Footer and notes

**VIEW-69.** The footer shows key hints at the left and the kind of the
track at the right: `Markers`, `Sampled stacks` (points),
`Unclocked stacks` (aggregate) or `Exclusive spans` (intervals).

**VIEW-70.** The hint line is one of four fixed texts.

| Case | Text |
| --- | --- |
| markers-only track | `Pinch to zoom     Left / right marker     Enter use range     [ ] track` |
| time view | `Scroll depth     Pinch to zoom     Left / right step     Enter use range     G flame graph` |
| flame graph, aggregate track | `Scroll depth     Pinch to zoom     Double-click to focus     Esc back     [ ] track` |
| flame graph, timed track | `Scroll depth     Pinch to zoom     Double-click to focus     Esc back     G timeline     [ ] track` |

**VIEW-71.** When the profile has notes, the footer shows a badge
`Import notes ({n})`. Hovering it shows all notes, one per line, in a
panel above the footer. There is no other way to read them in the
window.

## 12. Stack viewer: input

**VIEW-72.** Pointer.

| Input | Where | Effect |
| --- | --- | --- |
| Move | anywhere | Hover highlight and tooltip of what is under the pointer. |
| Left press | a button, tab, heading, row, bar, tile or flag | The target's action. A press that is the second of a double-click passes "zoom" to the action. |
| Left press | the overview | Start a brush (VIEW-28). |
| Left press | anywhere else | Close the track menu if it is open. Otherwise nothing. |
| Left release | anywhere | Apply a brush in progress (VIEW-31). |

Actions happen on press, not on release. The first press of a
double-click has already run as a single click. There is no right
button action, no drag in the charts and no context menu.

**VIEW-73.** Wheel, trackpad scroll and pinch. A scroll event in lines
counts 24 pixels per line. `dx` and `dy` are the event's deltas in
pixels.

| Input | Where | Effect |
| --- | --- | --- |
| Scroll | track menu open | Scroll the menu (VIEW-23). |
| Scroll with Cmd or Ctrl | chart | Zoom around the pointer: AXIS-5 with the pointer position as anchor, zoom `exp(-dy * 0.008)`, pan 0. |
| Scroll with `abs(dx) > abs(dy)`, or with Shift | chart | Pan: AXIS-5 with anchor 0.5, zoom 1, pan `-delta / chart width`, where `delta` is `dx` when `abs(dx) > abs(dy)` and `dy` otherwise. |
| Scroll, otherwise | chart | Scroll rows: top row minus `dy / 21`, clamped (FLAME-16). |
| Scroll | table | Scroll rows by `dy / 25`. |
| Scroll | Details | Scroll the call stack by `dy / 22`. |
| Pinch | chart | Zoom around the pointer: zoom `exp(-amount * 2)`. |

A plain vertical wheel never zooms. Zoom and pan act on the axis of the
shown chart. The top row is one value for both charts.

**VIEW-74.** Keys. Only key presses count, including repeats while a key
is held. A key with Cmd, Ctrl or Alt is ignored, except Cmd+C and
Ctrl+C.

| Key | Flame graph | Time view |
| --- | --- | --- |
| `[` | previous track | the same |
| `]` | next track | the same |
| `T` | open or close the track menu | the same |
| `G` | show the time view | show the flame graph |
| `+` or `=` | zoom in (VIEW-38) | the same, on the time axis |
| `-` | zoom out | the same |
| `0` | fit (VIEW-41) | the same |
| Enter | zoom to the focus (VIEW-39) | use the shown range (VIEW-42) |
| Left, Right | pan by 15% of the shown width | previous, next sample or event (VIEW-43) |
| Shift+Left, Shift+Right | pan by 15% | pan by 15% |
| Up, Down | scroll one row | the same |
| Escape | see VIEW-75 | see VIEW-75 |
| Cmd+C, Ctrl+C | copy (VIEW-67) | the same |

There are no keys to move the focus between bars, to move in a table,
to open or close a row, to change the table tab, to order the function
list, or to move the brush.

**VIEW-75.** Escape does the first thing that applies:

1. Close the track menu.
2. Cancel the brush.
3. Time view, zoomed: fit the time axis.
4. Time view, not zoomed: `All data` (VIEW-34).
5. Flame graph, with a camera history or zoomed: `Back` (VIEW-40).
6. Flame graph otherwise: `All data`.

Pressing Escape repeatedly therefore ends by discarding the selection
range.

## 13. Tooltips, colors and text

**VIEW-76.** The flame tooltip appears with no delay, 14 pixels right
and 17 below the pointer, kept inside the window. It is
`clamp(W * 0.38, 360, 700)` wide. It shows: a color swatch and the
function's name in bold; `Path`, the bar's total as an amount and as a
share of the selection total, then `Self` and the bar's self cost; and
the function's `detail` on a third line when it is not empty. It is
hidden during a brush and while the track menu is open.

**VIEW-77.** The time tooltip is `clamp(W * 0.40, 420, 720)` wide (at
least 520 on an intervals track).

- Over a flag: the marker's name and timestamp, and its `detail`.
- Over a tile of a points track: the name of the function at the
  hovered row, the timestamp of the column's representative sample,
  `Weight` and the sample's weight.
- Over a tile of an intervals track: `Exclusive span`, the name of the
  sample's leaf function, the sample's start and end timestamps inside
  the selection, and its duration. When the hovered row is a caller of
  that leaf, a line `via {caller name}` follows.
- When the column's group holds more than one sample (TIMELINE-11,
  TIMELINE-13): `{k} of {n} at this pixel    Left / right to step`,
  where `k` is the 1-based position of the representative in the group.
- The function's `detail`, last, when it is not empty.

**VIEW-78.** A function's color depends on its name only. It is used for
bars, tiles, swatches in tables, tooltips and Details.

1. A name that starts with `[` or `(` is gray, `8997ac`.
2. Otherwise take the first 24 bytes of the name (cut back to a
   character boundary), remove leading `<` characters, and keep the text
   before the first `:`, `.`, space or `/`.
3. Hash that text: start at 0 and for each byte do
   `hash = hash * 31 + byte`, wrapping.
4. The color is entry `hash mod 12` of this list: `8bbcf4`, `93dfc3`,
   `f5c285`, `b9affb`, `f69fa5`, `86ced9`, `f3b496`, `9bd0fb`, `cedb8b`,
   `e5abdf`, `98c9b5`, `c3bfef`.

So functions that share a leading path segment (a Rust crate, a script
module) share a color. Examples: `main` gives entry 1. `core::fmt::write`
and `<core::fmt::Arguments as core::fmt::Display>::fmt` both hash `core`
and give entry 11. `std::io::Write::write_all` gives entry 7.
`[unknown]` is gray. An empty name gives entry 0. A marker is always
orange (`ffaf72`), whatever its name.

**VIEW-79.** Color carries no cost. Nothing is colored by self cost, by
share, by module, by thread or by difference. A hovered bar or tile is
white, which hides its own color while the pointer is on it.

**VIEW-80.** Text that may not fit is truncated on one line.

- If the available width is less than the width of `...`, nothing is
  drawn.
- Only the first 1024 bytes of the text are considered (cut back to a
  character boundary).
- If the whole text fits, it is drawn with no dots.
- Otherwise the longest prefix is drawn such that the prefix and `...`
  fit, followed by `...`.
- Control characters are drawn as spaces.

Truncation is always at the end. A long name therefore loses its last
segment, which for a qualified name is the function itself. The chart
labels reduce this with the shortening of FLAME-22. Tables, tooltips and
Details do not shorten.

**VIEW-81.** The palette of the stack viewer:

| Use | Color |
| --- | --- |
| Window background | `101318` |
| Header, footer, table, tooltip | `171b22` |
| Chart background | `131820` |
| Buttons, hovered rows, track menu | `222832` |
| Selected row, hovered button | `263b4b` |
| Lines and meter tracks | `2c333f` |
| Text, bright | `f2f4f8` |
| Text, muted | `a9b4c4` |
| Text, dim | `8391a5` |
| Label text on bars and tiles | `101927` |
| Timestamps, widths, brush | `85bcfc` |
| Weights, active chart, active order | `70dec0` |
| Markers, track number, active table tab | `ffaf72` |
| Overview histogram | `487e9e` |
| Outline of other bars of the focused function | `ffdfad` |

Numbers and small captions use an 11 point monospace face. Names use
the system face at 13 points.

## 14. Stack viewer: scale and scheduling

**VIEW-82.** The stack viewer draws no frame while idle. It asks for a
frame only after it consumed an input event. Pinned by a test: after one
paint the viewer wants no further frame.

**VIEW-83.** There are no animations, no timers and no background work.
Every state change is complete inside the input event that caused it.
The next frame shows it.

**VIEW-84.** Every consumed event makes the viewer draw the whole
window again: all eight regions, from the state. The viewer keeps no
drawing between frames and has no partial repaint. All pointer events
and all scroll events are consumed, wherever they land. Whether the
toolkit then skips presenting a frame identical to the last one was not
checked for this spec.

**VIEW-85.** After warm-up, a hover frame makes no heap request: in the
flame graph, in the time view, over table rows and over the notes badge.
In the time view, a second pass of `]`, `[`, `+`, Enter and Escape makes
none either, in the input event or in the frame after it. Pinned by
tests.

**VIEW-86.** What a painted frame costs, by region:

| Region | Work per frame |
| --- | --- |
| Overview | 660 bins, always. |
| Flame graph | One range query per visible row (FLAME-8), then the bars in the shown range, with the skip of FLAME-21. At most about one bar per pixel per row. |
| Time view | Nothing when the viewport is unchanged (TIMELINE-25). Otherwise a full recompute, then the tiles. |
| Tables | Only the visible rows. The events table finds its first row by binary search (TIMELINE-24). |
| Details | Only the visible call stack rows. Reaching the first one walks up from the leaf by the scroll offset. |
| Hit targets | One entry per drawn button, row, bar and flag, rebuilt every frame. A pointer lookup scans them from the last one. |

**VIEW-87.** Level of detail exists in three places only: bars narrower
than a pixel are dropped (FLAME-19), samples that share a column are
reduced to one (TIMELINE-12, TIMELINE-14), and markers closer than 8
columns share one flag (TIMELINE-22). The time view tells how many
samples it hides. The flame graph does not.

**VIEW-88.** Work done inside an input event, before the next frame:

| Input | Work |
| --- | --- |
| Brush release, `Use range`, `All data` | Costs and flame layout of the new selection (FLAME-25). The function order again when it is not the default. |
| Track change | The same, plus the overview of the new track. |
| First show of the inverted tree for a selection | Group every path with self cost by function. |
| Ordering the function list | Sort all active functions. |
| Opening a function row | Scan the paths of the selection for its sites. |
| Click on a table row, a call stack frame or a tile | Find the path's bar (FLAME-10). |

None of this is bounded by the frame budget. The old benchmark reports
it as input time, apart from the frame (`frames-old.md`, FRAMELOG-79).

**VIEW-89.** The recording's size is bounded by the model's limits
(`model.md`): 4,000,000 samples and marks, 2,000,000 paths, 500,000
symbols, depth 1024, 8,192 tracks. The viewer adds no limit of its own
and has no reduced mode for large recordings.

**VIEW-90.** Text drawing keeps a table of the printable ASCII glyphs
per face and scale, and a cache of shaped runs for other text, at most
512 runs or 16,384 glyphs per face. A full cache is emptied at once.

## 15. The frame view

The frame view shows a frame log: one sample per frame callback with
its scope times (`frames-old.md`, sections 2 and 3).

**VIEW-91.** It has three modes. `LIVE` follows the newest 360 frames of
the running tool. `PAUSED` is a live session frozen on what was stored.
`REPLAY` shows a loaded log. The mode is shown at the top left, green
for live and orange otherwise, followed by `ev-ui  /  self`, or
`ev-ui  /  profile explorer` for a log of the viewer benchmark.

**VIEW-92.** A live session keeps the newest 16,384 frames. In live
mode the view asks for a new frame after every frame: it redraws
continuously, because its own frames are what it measures. In paused
and replay mode it draws only after input. Pinned by tests.

**VIEW-93.** The view has a window (the frames shown in the timeline)
and an optional selection inside it. Everything below the timeline
describes the selection, or the window when nothing is selected.

**VIEW-94.** Layout, top to bottom: a header with the mode and the
buttons `Pause   Space` or `Resume   Space` (not in replay),
`Pin baseline  B` or `Unpin baseline  B`, `Worst  W`, `Reset  Esc`; a
row of seven metrics; the panel `Frame time`, `round(H * 0.32)` high;
below it the panel `Flame graph` on the left 61% and the panel
`Hot spots` on the right; a status line.

**VIEW-95.** The metrics are `P50  CALLBACK`, `P95`, `P99` and `PEAK`
in microseconds, `ALLOCATIONS` per frame (mean), `GPU  LATEST` in
microseconds (the last sample of the selection that has one, `--` when
none), and last either `INPUT TO SCREEN` in milliseconds at the 95th
percentile (live mode) or `INPUT ROUTING` in microseconds on average
(otherwise). A value of 10000 or more prints without decimals, a
smaller one with one. Percentiles follow `frames-old.md`, section 10.

**VIEW-96.** The `Frame time` panel plots one stacked bar per column.
From the bottom: the five phases Build, Layout, Hash, Paint, Present in
their colors, then the rest of the callback in gray. A red cap marks a
frame that was not submitted. The vertical axis runs from 0 to 1.06
times the peak, with five labeled lines in microseconds. Up to five
frame numbers `#{n}` label the horizontal axis. A legend names the
phases.

**VIEW-97.** When the window holds more frames than the plot has pixel
columns, each column shows the slowest frame of its share of the
window: frames `floor(c * n / columns)` up to
`floor((c + 1) * n / columns)`, the last one among equals. Hover, click
and the bar all use that same frame. A slow frame is therefore never
hidden by reduction.

**VIEW-98.** Hovering the plot shows a hairline and a box with the
frame number, its duration in microseconds with two decimals, its heap
requests and drawn instances, and for a viewer benchmark frame the
scripted input and its routing time.

**VIEW-99.** The `Flame graph` panel shows the scope tree of the
selection as nested bands. The root band is the focused scope at full
width. Children are placed left to right in their declared order, each
`parent width * child inclusive time / parent inclusive time` wide. A
band narrower than a pixel is dropped with its children. A band shows
its name and, if it fits, its mean time. Below, one line states the
hovered scope (or the root): mean total, mean self and share of the
frame.

**VIEW-100.** Clicking a band or a `Hot spots` row focuses that scope.
Clicking the focused scope returns to the whole frame.

**VIEW-101.** `Hot spots` lists the scopes by self time, largest first,
as many as fit, with a proportional bar, the mean self time and the mean
total in microseconds. With a pinned baseline the last column is `DELTA`
instead: the difference of mean self time to the baseline, with a sign,
orange when slower, green when faster, dim when it rounds to `0.00`.

**VIEW-102.** The status line shows the stored frame count, mean
instances, draws and bytes per frame, and the counts of frames over
budget, skipped and failed.

**VIEW-103.** Keys, without modifiers only.

| Key | Effect |
| --- | --- |
| Space | Pause, or resume and clear the selection. Nothing in replay. Not on repeat. |
| Left, Right | Pause. Select the single frame before the selection start, or after its end. The window scrolls just enough to contain it. |
| `W` | Pause. Select the slowest frame of the window. |
| `B` | Pin the selection's summary as the baseline, or unpin. Not on repeat. |
| Escape | Reset: focus the whole frame, clear the selection, show all stored frames. |

**VIEW-104.** Pointer and wheel in the plot.

| Input | Effect |
| --- | --- |
| Press | Pause. Start a selection at the frame under the pointer. |
| Drag | Extend the selection to the frame under the pointer, both ends included. |
| Scroll with `abs(dx) > abs(dy)` | Pan the window by `dx` pixels worth of bars. |
| Scroll otherwise | Zoom the window around the pointer by `exp(-dy * 0.007)`. |
| Pinch | Zoom around the pointer by `exp(-amount * 2)`. |

Zoom and pan pause, clear the selection, and keep fractions between
events like AXIS-3. The window is at least one frame and at most all
stored frames.

**VIEW-105.** Leaving live mode freezes the window on the stored
frames. While the ring is full and still recording, the window shifts
with it so that it keeps showing the same frames.

**VIEW-106.** A pinned baseline is a summary, not a set of frames. It
is taken from the current selection with `B`, or given at start from a
second log. It affects only the `DELTA` column.

## 16. Worked examples

All examples use one profile. Paths: `app > paint` (H) and
`app > input` (I). Track 1 `main`, points, unit time: samples at tick 0
(weight 3, H), tick 30 (weight 2, H) and tick 99 (weight 4, I). Track 2
`worker`, intervals: `[0, 10)` on I and `[80, 100)` on H, and a marker
named `app` at tick 42. The recording is 100 ticks long. The viewer
opens on track 1 with the range `[0, 100)` in a window of 1320 by 820.

**Brush and zoom.** Press in the overview at half its width and release
at its left edge: the range is `[0, 50)` and the total is 5. Escape: the
range is `[0, 100)` again and the total 9. Double-click the leftmost bar
of the second chart row (`app > paint`, total 5): the weight axis shows
`[0, 5)` and the total is still 9. Escape: the axis shows `[0, 9)`.

**Brush grabs.** With the range `[25, 75)`: press at 25% of the overview
(the start handle) and move to 50%. The preview is `[50, 75)` and the
selection is still `[25, 75)`. Press Escape, then release: nothing
changed. Press at 50% (the center, a "move" grab) and release at 150%:
the range is `[50, 100)` and the total 4.

A pinned case of VIEW-29 with a domain `[0, 1000)` on an overview from
x 20 to x 1020 and the range `[100, 500)`: pressing at x 123 grabs the
start edge at unit 103. Moving to x 300 gives `[277, 500)`. Moving to
x 700 gives `[499, 500)`. Pressing at x 517 grabs the end edge at unit
497. Moving to x 230 gives `[100, 213)`. Moving to x -25 gives
`[100, 101)`.

**Tracks keep the range.** With the range `[30, 42)` the total is 2.
`]` shows track 2 with the same range and the total 0. `[` shows track 1
with the total 2.

**Time view.** `G`. Click the first column of the second tile row: the
sample at tick 0 is selected. Right three times: the sample at tick 30,
the sample at tick 99, and the same one again. The middle of the second
tile row, where no sample is, has nothing to click. `+`: the time axis
shows `[25, 75)`. `G`: the flame graph
still shows `[0, 9)` with the total 9. `G`, Enter: the range is
`[25, 75)`, the total 2, and no sample is selected.

**Intervals and a marker.** `]`, `G`. Click the flag at 42% of the
chart: the marker is selected and Cmd+C copies `app`. Double-click the
first tile of the second row: the time axis shows `[0, 10)` and the
marker is deselected. Right: the second sample is selected, the shown
range now contains tick 80, and the total is still 30.

**Clipping.** Track 2 with the range `[8, 85)`: the total is 7. The
first sample reads start 8, duration 2. The second reads start 80,
duration 5. Double-click the first tile of the first row, which is the
caller `app`: the first sample is selected, the focus is the sample's
own path `app > input`, and the time axis shows `[8, 10)`. The events
table lists the first sample, the marker, the second sample. From the
first sample, Right selects the marker and Right again the second
sample. Double-clicking the third row shows `[80, 85)`.

**Copy stack.** With paths `main > draw > paint` (weight 8) and
`tick > draw > paint` (weight 3), where `paint` has the detail
`ui.rs:8`: opening the `paint` row lists two sites. Clicking the second
and then `Copy stack` puts three lines on the clipboard:
`paint  ui.rs:8`, `draw`, `tick`. (The old test gives the middle
function a non-ASCII name and expects it unchanged.)

**Inverted rows keep their leaf.** Folded stacks `entry;paint 70`,
`entry;layout 20`, `entry 10`. The inverted tree lists `paint`, `layout`
and `entry`. Opening `paint` and `layout` gives five rows. Clicking row
2 (`entry` under `paint`) highlights only that row, `Copy` gives
`entry`, and `Copy stack` gives `paint` then `entry`. Clicking row 4
(`entry` under `layout`) gives `layout` then `entry`. Clicking row 5
(`entry` as a leaf) gives `entry` alone.

**Markers-only track.** A track with markers at ticks 0, 0 and 80 opens
in the time view with the events table. Selecting the first flag and
pressing `Next` twice selects the second and then the third marker. The
second marker shares tick 0 with the first and has no flag of its own.
`G` does nothing on this track. After visiting another track and
choosing `Call tree` there, coming back shows the events table, and
leaving again shows `Call tree`.

## Implementation accidents

These are effects of how the old code was written. They are not
requirements.

**VIEW-107.** The whole window is drawn by hand into one surface. It
uses none of the toolkit's widgets, so it has no keyboard focus order,
no accessibility roles and no text selection (`Profiler::build` in
`main.rs` reserves one element with no role).

**VIEW-108.** Positions are absolute window coordinates. The layout
assumes the drawing area starts at the window's origin
(`Layout::new`, `explore.rs`).

**VIEW-109.** The overview always has 660 bins, whatever its width
(`Explorer::new`, `explore.rs`).

**VIEW-110.** Hit testing uses the targets of the last painted frame
(`Explorer::hit`, `explore.rs`). Two clicks can arrive before a paint.
The code guards against this by dropping its targets after actions that
move rows (`Explorer::action`, `explore/input.rs`) and by checking that
a row still holds the expected entry (`Rows::toggle`,
`explore/rows.rs`). The second click is then lost.

**VIEW-111.** Losing window focus clears the pointer, the brush and the
menu and does not ask for a frame (`Explorer::input`,
`explore/input.rs`). A tooltip can stay on screen until the next event.

**VIEW-112.** Keys keep working while the track menu is open. `+`, the
arrows and Enter change the chart behind the dimmed overlay
(`Explorer::key`, `explore/input.rs`).

**VIEW-113.** A double-click on a button runs its action twice, once per
press (`Explorer::input`).

**VIEW-114.** `All data` is shown even when all data is selected, and
then means `Fit` (`Explorer::action`).

**VIEW-115.** `Fit` puts the top row at 0, not at the initial top row
of FLAME-15, so the common prefix it skipped at start is back
(`Explorer::action`).

**VIEW-116.** The top row is one value shared by the flame graph and
the time view (`Selection::depth`, `explore.rs`), although the time
view has one row less.

**VIEW-117.** The note of an events row counts within the whole track,
not within the selection (`Explorer::event_rows`,
`explore/events.rs`).

**VIEW-118.** The description `ns` of VIEW-33 can never appear: every
case with time units is matched earlier (`Explorer::activity`,
`explore/paint.rs`).

**VIEW-119.** The brush works on aggregate tracks only because the
overview code does not distinguish them (`Explorer::input` passes the
domain to `Brush::new`). A range of cumulative weight in input order has
no meaning for most aggregate files.

**VIEW-120.** The flame graph marks other bars of the focused function
and the time view does not (`Explorer::chart` in `explore/chart.rs`
against `Explorer::clock_chart` in `explore/time.rs`). Their outline
widths differ too.

**VIEW-121.** The color hash runs in the machine's word size
(`tint`, `explore.rs`). A 32-bit build would color differently.

**VIEW-122.** A numeric label is formatted into a fixed buffer of 256
bytes and the program stops if one does not fit (`Label::format`,
`canvas.rs`).

**VIEW-123.** In the frame view, a plain vertical wheel zooms
(`View::input`, `view.rs`), while in the stack viewer it scrolls rows
and zoom needs Cmd or Ctrl (`Explorer::scroll`, `explore/input.rs`).

**VIEW-124.** In the frame view, Reset during live mode sets the window
to all stored frames and the next frame sets it back to the newest 360
(`View::action` and `View::update`, `view.rs`). Space does nothing in
replay, and the header still reads `Reset  Esc` next to a missing pause
button.

## Old tests mapped to rules

| Old test | File | Rules |
| --- | --- | --- |
| `tint_groups_only_the_first_24_bytes_at_a_character_boundary` | `explore/tests.rs` | VIEW-78 |
| `functions_and_call_tree_keep_the_exact_site_and_copy_path` | `explore/tests.rs` | VIEW-54, 55, 58, 68, 85 |
| `sortable_functions_and_inverted_rows_link_to_concrete_stacks` | `explore/tests.rs` | VIEW-13, 52, 53, 56, 67 |
| `inverted_caller_keeps_its_sampled_leaf_and_selects_only_its_row` | `explore/tests.rs` | VIEW-18, 40, 56, 64, 67, 68 |
| `brush_selects_time_and_graph_zoom_preserves_the_denominator` | `explore/tests.rs` | VIEW-29, 31, 39, 40, 45, 75 |
| `thumb_drag_previews_then_applies_or_cancels` | `explore/tests.rs` | VIEW-28, 29, 30, 31 |
| `track_switch_preserves_the_clock_window_even_when_no_samples_overlap` | `explore/tests.rs` | VIEW-25, 26 |
| `switching_tracks_and_ranges_reuses_timeline_storage_without_stale_hits` | `explore/tests.rs` | VIEW-15, 85 |
| `switch_tracks_and_copy_the_actual_untruncated_symbol` | `explore/tests.rs` | VIEW-22, 24, 25, 67 |
| `clock_navigation_keeps_real_samples_separate_from_flame_weights` | `explore/tests.rs` | VIEW-38, 42, 43, 46 |
| `interval_focus_skips_gaps_and_marker_flags_copy_event_names` | `explore/tests.rs` | VIEW-43, 46, 47, 67 |
| `marker_navigation_starts_from_the_flag_outside_the_event_table` | `explore/tests.rs` | VIEW-43 |
| `marker_only_tracks_open_the_event_list_and_step_coincident_flags` | `explore/tests.rs` | VIEW-16, 43 |
| `clicking_an_interval_caller_inspects_the_clipped_exclusive_leaf` | `explore/tests.rs` | VIEW-46, 59 |
| `event_log_aligns_clipped_intervals_and_includes_the_marker_in_the_gap` | `explore/tests.rs` | VIEW-43, 59 |
| `hovering_the_import_notice_reveals_the_notes_without_steady_allocations` | `explore/tests.rs` | VIEW-71, 85 |
| `clock_hover_does_not_allocate_after_warmup`, `warm_hover_uses_no_rust_allocations` | `explore/tests.rs` | VIEW-85 |
| the `draw` helper used by every test above | `explore/tests.rs` | VIEW-82 |
| `keep_the_opposite_handle_and_the_pointer_offset` | `explore/brush.rs` | VIEW-29 |
| `movement_clamps_the_whole_range_and_recovers_from_either_edge` | `explore/brush.rs` | VIEW-29 |
| `thin_ranges_still_offer_all_three_handles` | `explore/brush.rs` | VIEW-28 |
| `self_cost_includes_recursive_leaves_but_never_counts_callees_twice` | `explore/rows.rs` | VIEW-52, 54, 55, 56 |
| `labels_reserve_ellipsis_only_when_needed` | `canvas.rs` | VIEW-80 |
| `external_text_cache_tracks_scale_and_bounds_names` | `canvas.rs` | VIEW-90 |
| the three tests of `explore/workload.rs` | `explore/workload.rs` | the scripted input of `frames-old.md` (FRAMELOG-81 to 83), and VIEW-16, 38, 41, 42 |
| `paused_hover_scales_with_display_width` | `view.rs` | VIEW-97 (no heap request, bounded instructions for 81,920 frames on 1200 columns) |
| `zoom_resize_and_ring_wrap_refresh_the_reduced_peaks` | `view.rs` | VIEW-96, 97, 105 |
| `selecting_a_reduced_column_inspects_its_displayed_peak` | `view.rs` | VIEW-97, 103, 104, 106 |
| `zoom_and_pan_stay_inside_the_recording` | `view.rs` | VIEW-103, 104 |
| `stepping_during_a_drag_releases_the_old_anchor` | `view.rs` | VIEW-103, 104 |
| `small_gestures_accumulate_and_stop_at_the_boundary` | `view.rs` | VIEW-104 |
| `pin_uses_the_selection_even_before_the_next_paint` | `view.rs` | VIEW-106 |
| `a_rolling_ring_keeps_the_displayed_peak_under_the_pointer` | `view.rs` | VIEW-105 |
| `pause_stops_recording_and_frame_demand_until_input` | `main.rs` | VIEW-92 |
| `inspecting_a_recording_never_appends_local_samples` | `main.rs` | VIEW-92, 103 |

No old test pins the layout numbers of VIEW-10 and VIEW-11, the wheel
factors of VIEW-73, the tooltip contents, or the palette. Those rules
come from reading the source.

## Weaknesses and open questions

Each claim names the old file and function it was read from. Weaknesses
of the chart computations themselves are in `flame-timeline.md`.

Slow, or would not scale:

1. Every pointer move draws the whole window again. `Explorer::input`
   (`explore/input.rs`) reports every pointer and scroll event as
   consumed, `Profiler::pre_input` (`main.rs`) then asks for a frame,
   and `Explorer::draw` (`explore/paint.rs`) emits all eight regions.
   Nothing is retained between frames. The frame is cheap on small
   recordings and has no stated bound on large ones.
2. The flame graph is walked again on every such frame.
   `Explorer::chart` (`explore/chart.rs`) queries each visible row and
   emits up to one bar per pixel per row: about 14 rows by 1272 columns
   at the default size, each with a hit target pushed in the same loop.
3. Hit testing is a linear scan. `Explorer::hit` (`explore.rs`) walks
   the target list from the end for each pointer event, and
   `Explorer::over` is evaluated once per drawn bar and row.
4. A new selection is computed inside the input event.
   `Explorer::select_range` (`explore.rs`) rebuilds costs and layout
   synchronously (see `flame-timeline.md`, weakness 1). On a large
   recording the window stops responding for that time. There is no
   progress display and no way to cancel.
5. Holding `[` or `]` repeats the track change, and each repeat
   recomputes everything (`Explorer::key` accepts repeats,
   `Explorer::choose_track`).
6. Loading blocks before the window exists (`open::run` and `viewer`
   in `open.rs`). A large file shows nothing until it is fully decoded.
7. The frame view sorts the durations of the whole selection whenever
   the selection changes, and in live mode on every frame
   (`View::update` in `view.rs` calling `Summary::of` in `stats.rs`).

Imprecise or misleading:

8. A range change throws away the user's place.
   `Explorer::select_range` resets the focus to the hottest function,
   the zoom, the row scroll, the table scroll and every expanded row.
   Comparing two ranges means finding the function again each time.
9. A track change does the same (`Explorer::choose_track`). The user
   cannot follow one function across threads.
10. Escape is overloaded (`Explorer::key`). The same key closes a menu,
    cancels a brush, steps back and finally discards the selection
    range, which is expensive to recompute and has no undo.
11. Selecting in one pane does not reveal in the others.
    `Explorer::select` (`explore/input.rs`) sets the focus and scrolls
    nothing. The call tree reveals only when its tab is opened
    (`Explorer::show_tab`). The function list never scrolls to the
    focused function.
12. End truncation hides the function name. `Canvas::fit_end`
    (`canvas.rs`) cuts at the right, so a long qualified name shows its
    namespace and loses the function, in tables, tooltips and Details.
    Only chart labels are shortened (`chart_label`,
    `explore/chart.rs`).
13. Twelve colors keyed by the first path segment (`tint`,
    `explore.rs`). All functions of one crate have one color, so
    adjacent bars differ only by a one pixel gap. Unrelated prefixes
    collide. A name without a separator, such as a C symbol, is colored
    by a hash of its first 24 bytes, which groups nothing.
14. A hovered bar turns white (`Explorer::chart`), which removes the
    one cue that ties it to its table row.
15. The tooltip of a points tile shows the weight of one representative
    sample of the column (`Explorer::time_tooltip`,
    `explore/time.rs`), not the weight of the column.
16. The call stack in Details shows 6 frames at the default size and 3
    at the minimum (`Layout::stack_page`, `explore.rs`). The model
    allows 1024. The scrollbars cannot be dragged (`scrollbar`,
    `explore/paint.rs`, registers no target), so a deep stack is read
    6 frames at a time by wheel.
17. The overview has no time labels (`Explorer::histogram`,
    `explore/paint.rs`). The only numbers are the bounds of the
    selection.
18. Shares are shown with two decimals from floating point
    (`percent`, `explore.rs`) and can disagree with the text summary in
    the last digit.
19. In the frame view, the slowest frame of a column is shown and the
    others are not (`View::column_peak`, `view.rs`). A column of 200
    fast frames and one slow frame looks like a slow column. Nothing
    shows how many frames a column holds.

What a developer deep into performance work would miss. Each item was
checked against the code:

20. No search and no filter. There is no text input anywhere in the
    window (`Explorer::key` handles only the keys of VIEW-74). The user
    cannot find a function by name, cannot highlight matches, and
    cannot see the share of matching samples.
21. No sandwich view. For one function the window shows its totals
    (`Explorer::stack_details`, `explore/table.rs`), its sites
    (`Rows::toggle`) and, in the inverted tree, callers of sampled
    leaves. Nothing merges the callees of a function across its call
    sites.
22. No inverted flame graph. The chart is always callers above callees
    (`Explorer::chart`). The inverted tree is a table only.
23. No differential view. Two recordings can be compared only in the
    Markdown report (`compare.md`). The frame view has a pinned
    baseline for scope means (`View::table`, `view.rs`), nothing more.
24. Keyboard navigation is partial. Keys zoom, pan, scroll rows, switch
    track and chart, and step through samples in the time view. No key
    moves the focus in the flame graph, moves in a table, opens a row,
    changes the tab or the order, or sets the range except Enter in the
    time view (`Explorer::key`).
25. No lasting zoom history. `Explorer::zoom_into` (`explore.rs`)
    records only zooms made by double-click or `Focus`, at most 64. A
    wheel zoom or a pan is not recorded. The time view has no history.
    A range or track change clears it. There is no forward step and
    nothing is saved between runs.
26. No lanes. One track is shown at a time (`Explorer::active`). The
    overview shows the same single track. Threads cannot be seen side
    by side, and several tracks can be combined only from the command
    line.
27. No range selection in the time view (VIEW-49). No drag to pan
    either: `Explorer::input` ignores a press on the chart that hits no
    target.
28. No reload and no second recording in a session (VIEW-3).
29. Nothing can be exported from the window except a name and a stack
    as text (`Explorer::copy`, `explore/input.rs`). No numbers, no
    table, no selection as a command line.
30. No module in the tables or the colors. The old symbol has only
    `name` and `detail` (`model.md`, "Differences from the old model").
31. No samples-per-second, no sampling interval, no share of the track
    in the selection line (`Explorer::activity`, `explore/paint.rs`).
32. No thread CPU time anywhere, although the model carries it
    (TRACK-8).
33. No cost per source line or per address inside a function. The
    model keeps only where a function is defined (SYM-3), in the old
    code as free text in `detail`.
34. No resizing of panes (`Layout::new`). The table shows 9 rows at the
    default size.

Open questions:

- Which state should survive a range change? At least the focus (by
  function or by path), the expanded rows and the table scroll seem
  worth keeping.
- Should a range change be previewed live during the drag? That needs
  costs that are cheap for any range.
- Should the selection be a stack (undo and redo for range, track and
  zoom alike), so that Escape is safe?
- How should several tracks be chosen in the window, now that a
  selection can name several (SEL-8)?
- What replaces the color key: module, or a stable hash of name and
  module, or a cost-based scale? Should the key be a choice?
- Should names be truncated in the middle or at the start, so that the
  function survives?
- Does the frame view remain a separate view, or does the frame
  recording become tracks of the one viewer (`frames-old.md`)?
- The charter sets the budget for pan, zoom, scroll and hover. Should
  applying a new selection have a budget of its own, with work off the
  input path?
