# What ev-ui reports about a frame today

This file describes what an application built on ev-ui can learn about
one frame from the toolkit as it is today, and the Chrome trace the
toolkit's draw measurement writes. It is input for the design of the
app-agnostic frame recording. It describes the toolkit, not the
profiler. The rules are facts to design against, not behavior the new
tool has to reproduce.

Sources, in the ev-ui repository as read on 2026-12-20: in
`crates/ev-ui/src`, the `PhaseTimes`, `Cause` and `FrameStats`
definitions and the frame procedure in `driver.rs`; `present.rs`;
`latency.rs`; `selection_measure.rs`; `selection_measure/chrome.rs`;
`selection_measure_tests.rs`. Also `FrameTime` and `FrameKind` in
`crates/ev-host/src/event.rs`, and `RenderStats` and `RenderTiming` in
`crates/ev-draw/src/render.rs`. How the old profiler used these values is
in `frames-old.md`.

Words used below:

| Word | Meaning |
| --- | --- |
| driver | The toolkit object that turns host events into frames for one window. |
| presenter | The object that turns a finished frame into pixels: a GPU presenter on macOS, a counting presenter in headless runs. |
| host clock | The monotonic clock of the window host, in nanoseconds from a host-defined epoch. Frame times, input times and display times use it. |
| serial | The presenter's count of frames it submitted, starting at 1. 0 means the presenter does not track submissions. |
| draw | One call of the presenter for one frame. |

## 1. What is available where

**TOOLKIT-1** Availability of each group of values:

| Values | Without features | Only with the `perf` feature | Platform limits |
| --- | --- | --- | --- |
| `FrameTime`, `FrameKind` | yes | | |
| `PhaseTimes`, `Cause`, `FrameStats` | yes | | |
| `RenderStats` | yes | | |
| `Presentation`, the outcome of the last frame | yes | | |
| presenter feedback: serial, display time, drop report, GPU time | yes | | Real values only from the macOS GPU presenter. The default answers are "unknown". |
| `Latency`, `LatencyCounts` | yes | | Empty unless the presenter reports display times and the host stamps input events. |
| `RenderTiming` (render stages) and the measured presenter call | | yes | Filled only by the macOS GPU presenter. |
| the draw measurement: `Draw`, `Report`, `annotate`, the Chrome trace writer | | yes | Highlight timestamps need macOS. |

**TOOLKIT-2** There is no per-frame callback or sink. An application, or
a harness around it, reads the values by polling the driver after it has
delivered a frame event, or reads the previous frame's values while
building the next one. The `perf` draw measurement is the only place
where the toolkit itself keeps a record per frame.

**TOOLKIT-3** The read points are:

| Read point | Gives |
| --- | --- |
| driver, after a frame | `FrameStats` of the last frame; the outcome of its presentation attempt; the count of frames that reused the previous submission; the latency summary and counts; the presenter itself. |
| build context, during a frame | `FrameStats` of the frame before, except `cause`, which is this frame's; the `FrameTime` of this frame; the latency summary and counts. |
| paint context, during a frame | This frame's start time on the host clock, and the time left before its refresh target. |

## 2. Frame timing as delivered by the host

**TOOLKIT-4** Every frame event carries a `FrameTime`:

| Field | Unit | Meaning |
| --- | --- | --- |
| `now` | host clock, ns | When the frame callback began. The draw trace calls this the dispatch time. |
| `target` | host clock, ns | When the next refresh happens. A frame committed in time is on screen then. An estimate for `Immediate` and `Resize` frames. |
| `interval` | ns | The display's refresh interval as the display link or screen reports it. It follows the window to another screen. 0 for a synchronous flush made outside the display clock. |
| `kind` | name | `Clock`: asked for by the display clock, about one refresh before `target`. `Immediate`: delivered without waiting for the clock. `Resize`: must be presented inside a resize transaction. |

## 3. Phase times

**TOOLKIT-5** `PhaseTimes` holds six durations in nanoseconds for the
last frame. They are measured with the process's monotonic clock, not
the host clock.

| Field | What it spans |
| --- | --- |
| `input` | Time spent routing pointer, scroll, magnify and key events, including hit testing and interception, accumulated since the previous frame began. It is taken and reset when a frame starts. Text input, file drops and other events are not included. |
| `build` | From the start of the frame to the end of the build: binding pending text input, the application's build callback, its after-build callback, closing the build. |
| `layout` | The layout passes, any application-driven logical layout, and moving hover to the new layout. |
| `hash` | Hashing the paint units. Close to 0 when layout reports that nothing changed. |
| `paint` | Rebuilding chunks, assembling the frame, the application's paint callbacks, committing the frame. |
| `render` | The present step: the presenter call, or the decision to reuse the previous submission, and the bookkeeping right after it. |

**TOOLKIT-6** `build`, `layout`, `hash`, `paint` and `render` are
consecutive spans of one frame. Their sum is at most the wall time of the
frame callback. The remainder is driver work between and after the
phases and is not reported as a phase. `input` happens before the frame
and is not part of that sum.

**TOOLKIT-7** `render` is wall time on the UI thread and includes waits
inside the presenter call, such as waiting for a drawable. It is not GPU
time.

## 4. Cause

**TOOLKIT-8** `Cause` says why the driver drew a frame. It has a `kind`,
a fixed lower-case name, and for some kinds the source location (file and
line) of the call that asked. Only the first request since the previous
frame is kept. A frame nobody asked for has kind `host`.

**TOOLKIT-9** The kinds found in the driver:

| Kind | Asked by | Location |
| --- | --- | --- |
| `input` | pointer, scroll, magnify, key, text or file-drop input | no |
| `wake` | a host wake: the application asked, or worker results are ready and the window is visible | no |
| `build` | the application's build asked for another frame | yes |
| `paint` | the application's paint asked for another frame, or the painter needs one | yes |
| `hover` | layout moved another node under the pointer | no |
| `atlas` | a deferred glyph upload continues | no |
| `timer` | a frame requested for a later time came due | yes |
| `event` | the application's event callback; also appearance, accessibility and file-leave events | no |
| `command`, `start`, `pre_input` | the application's callback of that name | no |
| `resize` | the window changed size or scale | no |
| `focus` | the window lost key focus | no |
| `visible` | the window became visible | no |
| `retry` | a retry after a missing drawable or a reported drop | no |
| `input-scene-canceled` | an asynchronous pointer route was canceled | no |
| `host` | nobody; the host delivered a frame | no |

The toolkit's own documentation of `Cause` lists fewer kinds than the
code produces (`atlas` and `input-scene-canceled` are missing there). A
few more internal callback names can appear when the application asks
for a frame inside them: `after build`, `native browser`,
`native browser placement`, `selection measure`,
`input-scene-app-release`. The set is not closed and not versioned.

**TOOLKIT-10** Besides the cause of a frame, the driver knows at the end
of the frame what, if anything, asked for the following one: `build`,
`paint`, `hover`, `atlas` or `retry`, in that order of precedence. This
"next" value is recorded only by the draw measurement (TOOLKIT-28). It
is not in `FrameStats`.

## 5. FrameStats

**TOOLKIT-11** `FrameStats` describes the last frame:

| Field | Unit | Meaning |
| --- | --- | --- |
| `cause` | - | Why this frame was drawn (section 4). |
| `frames` | count | Frames built so far, including those that reused the previous submission. It grows by one per frame. |
| `nodes` | count | Interface nodes declared, the implicit root included. |
| `texts_shaped` | count | Texts shaped on the UI thread this frame, worker results excluded. |
| `texts_wrapped` | count | Texts wrapped on the UI thread this frame, worker results excluded. |
| `duplicate_ids` | count | Node identifiers declared twice under one parent. |
| `nodes_cached` | count | Nodes copied from the previous frame instead of declared. |
| `layers` | count | Paint units in the frame. |
| `layers_rebuilt` | count | Chunks rebuilt because their hash changed or they were new. |
| `instances_emitted` | count | Drawing instances emitted: those of rebuilt chunks and the transients. |
| `render` | - | What the renderer reported (section 6). A reused frame has only `skipped` set. |
| `phases` | ns | Section 3. |
| `oldest_input` | host clock, ns, optional | The host's timestamp of the oldest input this frame's scene carries, including input from an earlier attempt that was not shown. Absent when no input is pending or the host does not stamp events. |
| `gpu_time` | duration, optional | The GPU time of the newest frame the GPU has completed. It lags the frame being drawn. It is not this frame's GPU time. |
| `presented` | 8 optional host-clock times | When each of the eight submissions before this one reached the screen, newest first, for those whose time is known so far. They lag the draw by a refresh or two. |

**TOOLKIT-12** The values of a frame are complete only after its frame
event returns. `phases` and `frames` are stored at the end of the frame.

## 6. RenderStats

**TOOLKIT-13** `RenderStats` is the renderer's report for one draw:

| Field | Unit | Meaning |
| --- | --- | --- |
| `draw_calls` | count | Draws issued, including images and block switches. |
| `instances` | count | Logical instances, counted once across passes. |
| `index_bytes` | bytes | Index data written this frame: everything after a change of spans, only the transients when the list is reused. |
| `slot_bytes` | bytes | The slot table uploaded this frame. |
| `atlas_bytes` | bytes | Glyph atlas pixels uploaded this frame. |
| `atlas_pending` | flag | The attempt was skipped but advanced required uploads. |
| `index_list_reused` | flag | The index list of the previous frame was reused. |
| `images` | count | Image draws that found their image or a fallback. |
| `images_missing` | count | Visible image draws with nothing to draw yet. |
| `image_nanos` | ns | Cost of resolving and encoding the frame's images on the render thread. |
| `skipped` | flag | Nothing was drawn: no drawable was available or needed, uploads are pending, or the headless renderer rejected the frame. |

## 7. Presentation outcome

**TOOLKIT-14** After each frame the driver holds the outcome of its
on-screen attempt:

| Outcome | Meaning |
| --- | --- |
| `Submitted` | Accepted for drawing. The display time may still be unknown. |
| `Covered` | Confirmed occlusion. A visibility change will ask for a fresh frame. |
| `Unavailable` | The drawable was temporarily unavailable. A paced retry is allowed. |
| `Deferred` | Required glyph uploads advanced. The next frame gets a fresh upload budget. |
| `Failed` | This attempt failed for good. Its input attribution is dropped. |
| none | Before the first frame, and whenever the frame reused the previous submission without an attempt. |

**TOOLKIT-15** By default a presenter classifies a draw from its
`RenderStats`: pending uploads give `Deferred`, another skip gives
`Unavailable`, anything else `Submitted`. The headless presenter reports
a skip as `Failed`. A frame for a window the host no longer has is
`Failed`.

**TOOLKIT-16** The driver skips the presenter when the frame equals the
last submitted one and the presenter can keep showing it. It counts
those frames. An application can force the next frame through the
presenter. While a draw measurement is active, every frame of the
observed window goes through the presenter (TOOLKIT-24).

**TOOLKIT-17** `Submitted` is not "shown". Whether and when a submitted
frame reached the display is a separate, later report (section 8).

## 8. Presenter feedback

**TOOLKIT-18** A presenter can answer these questions. Each has a
default that means "unknown".

| Question | Answer | Default |
| --- | --- | --- |
| serial | The most recent submission's number. It advances only for submitted frames. | 0 |
| displayed at (serial) | The host-clock time that submission reached the screen, once known. | unknown |
| was dropped (serial) | True only if the display explicitly reported dropping it. Missing, late or unsupported feedback is not a drop. | false |
| GPU time | The GPU's execution time of the newest completed submission. Unknown for a failed command or an invalid interval. | unknown |

**TOOLKIT-19** Display feedback arrives on a system thread some time
after the draw: usually one or two refreshes, more with a deeper
drawable queue, and possibly never. A consumer must poll. A frame is in
one of three states after submission: shown at a time, explicitly
dropped, or no report.

**TOOLKIT-20** The GPU time the driver exposes is not tied to a serial.
After a frame it describes whichever submission the GPU finished last.
Only a harness that waits for the GPU after each frame, as the old
benchmark does, can attribute it to that frame.

## 9. Input-to-display latency

**TOOLKIT-21** A latency sample is the display time of a submission
minus the host timestamp of the oldest input event that submission
carries, in nanoseconds, never negative. Only a frame that produced a
new serial and carries timestamped input enters. Several events can
share one frame.

**TOOLKIT-22** The driver keeps:

| Value | Meaning |
| --- | --- |
| `Latency.samples` | How many samples the summary covers, at most 256 (the most recent). |
| `Latency.p50`, `p95`, `max` | Over those samples. The percentile P is the value at zero-based position `floor((n - 1) * P / 100)` of the ascending order. This is not the nearest-rank rule the old profiler uses for frame times. |
| `LatencyCounts.presented` | Submissions with input whose display time was collected, since the last reset. |
| `LatencyCounts.dropped` | Submissions with input that were explicitly dropped. |
| `LatencyCounts.evicted` | Unresolved submissions displaced because more than 8 were waiting. A later report for them no longer counts. |
| `LatencyCounts.pending` | Submissions still waiting for feedback, at most 8. |

The total of the four counts is the number of submissions that carried
timestamped input. The summary is all zeros when there are no samples.

Pinned by toolkit tests: a submission becomes a sample only once its
display time is known and is sampled once; nine unresolved submissions
are needed before one is evicted; a late report for an evicted serial
does not enter the samples; with serials 101 to 356 in the window and
latency of serial times 1000 ns, `max` is 356 us, `p50` is 228 us and
`p95` is 343 us.

**TOOLKIT-23** Reports are collected during normal frames. They can also
be collected on demand without drawing or scheduling a frame. The
latency state can be reset for a new measurement span.

## 10. The draw measurement (`perf` feature)

**TOOLKIT-24** One measurement can be active per UI thread. It observes
one window. It is started for draws only, with a capacity of 8192 draws
or a given capacity, or for draws plus the pointer input and painted
selection of one surface. Starting a second one while one is active is a
programming error and panics. Stopping returns the report. While active:

- storage for the draws is reserved at the start, and a measured frame
  makes no heap request (pinned by a toolkit test over 50 animating
  frames with an annotation each);
- every requested frame of the observed window calls the presenter, even
  for unchanged content;
- the measurement does not request frames and does not override the
  presenter's visibility checks.

**TOOLKIT-25** The report holds: the draws in order; `overflow`, the
number of records that did not fit (draws beyond the capacity, inputs
beyond 8192); `evicted`, the number of submissions whose feedback slot
was taken because more than 32 were waiting; and, for a surface
measurement, the received and applied pointer inputs and the count of
edge-scroll changes. Draws beyond the capacity never replace earlier
ones. A capacity of 0 counts every draw as overflow.

**TOOLKIT-26** Display feedback for recorded draws is collected at the
start of each later draw, and when the application sets a host timer
with the reserved identifier 18446744073709551614 (the largest 64-bit
value minus one). That timer collects late reports without drawing and
without requesting a frame.

**TOOLKIT-27** The application can attach up to two named values to the
frame being built. A name is an ASCII identifier (letters, digits,
underscore), otherwise the call panics whether or not a measurement is
active. A repeated name replaces its value. A third name is ignored.
Values attached outside a frame are cleared when the next frame starts.
Values are unsigned 64-bit integers.

**TOOLKIT-28** One `Draw` record is kept per presenter call:

| Field | Unit | Meaning |
| --- | --- | --- |
| `time` | - | The frame's `FrameTime` (section 2). |
| `phases` | ns | The frame's `PhaseTimes`. `render` is filled in when the frame ends. |
| `build_begin` | host clock | When the frame's build began. `build`, `layout`, `hash` and `paint` ran end to end from here. |
| `begin`, `end` | host clock | Just before and just after the presenter call. |
| `serial` | optional | The submission's serial. Present only when the outcome was `Submitted` and the presenter's serial advanced. |
| `skipped` | flag | The renderer reported a skip. |
| `render_stats` | - | Section 6. |
| `render_timing` | optional | Render stages, when the backend timed the attempt (TOOLKIT-29). |
| `presented` | optional host clock | When the display showed this serial, once reported. |
| `dropped` | flag | The display explicitly dropped this serial. Missing feedback and skipped draws leave it false. |
| `cause` | - | What asked for this frame. |
| `next` | optional | What this frame asked for the following one (TOOLKIT-10). |
| `driver_ns` | optional ns | Wall time of the whole frame in the driver, from before the build to after the frame's follow-up work. Present once the frame ended. |
| `browser_placement_ns` | optional ns | Time of the application's native-view placement callback after the present step. |
| `annotations` | up to 2 pairs | TOOLKIT-27. |
| `highlight` | optional | Surface measurement only: which selection update this draw painted. |

**TOOLKIT-29** `RenderTiming` has an optional begin and end, on the
native display timebase, for each stage that ran: glyph atlas upload,
drawable acquisition, command buffer creation, encoding, commit, and the
wait used for resize frames. It also has the time waited for the atlas
lock and the atlas bytes uploaded.

Pinned by toolkit tests: a draw-only measurement records no inputs; a
visible repeated draw is not skipped while measuring; a draw's
`phases.render` equals the driver's render phase; a display time
reported later through the drain timer is joined to its draw without
another frame; explicit drops free their feedback slots so that a
delayed report for an older serial is still collected; each frame keeps
only its own annotations and build start.

## 11. The Chrome trace the draw measurement writes

**TOOLKIT-30** A report can be written as one Chrome Trace Event JSON
document. There are two forms: plain, and with an age budget in
thousandths of a refresh (for example 2100 for 2.1 refreshes), which
adds a third track.

**TOOLKIT-31** The document is the object `{"traceEvents":[ ... ]}`.
Every event is on its own line. Every event after the three fixed
metadata lines starts with a comma. The last line is `]}`.

**TOOLKIT-32** All `ts` and `dur` values are microseconds written with
exactly three decimals, so nanoseconds are exact. All times are relative
to the origin: the dispatch time (`time.now`) of the first draw. Every
event has `"pid":1`.

**TOOLKIT-33** Tracks:

| `tid` | Thread name | Content |
| --- | --- | --- |
| 1 | `UI thread` | dispatch markers, frame and phase spans, the render span and its stages |
| 2 | `Display` | display instants and the intervals between them |
| 3 | `Age at display (<B refreshes)` | only with a budget; B is the budget as a decimal with three places, for example `2.100` |

The process name is `ev-ui`.

**TOOLKIT-34** For each draw, in recorded order, track 1 gets these
events:

| Order | `ph` | Name | When | `ts`, `dur` | `args` |
| --- | --- | --- | --- | --- | --- |
| 1 | `i` (scope `t`) | `Clock dispatch`, `Immediate dispatch` or `Resize dispatch` | always | dispatch time | TOOLKIT-35 |
| 2 | `X` | `frame` | phases fit (TOOLKIT-36) | from `build_begin` to `end` | none |
| 3 | `X` | `build`, `layout`, `hash`, `paint` | phases fit; each only if longer than 0 | consecutive from `build_begin`, each as long as its phase | none |
| 4 | `X` | `render` | `end` after `begin` | from `begin` to `end` | TOOLKIT-37 |
| 5 | `X` | `atlas upload`, `nextDrawable`, `command buffer`, `encode`, `commit`, `waitUntilScheduled` | the stage ran, has positive length and lies inside `begin`..`end` | the stage's own times | none |

A span of zero length is never written.

**TOOLKIT-35** The dispatch marker's `args`:

| Member | Type | Meaning |
| --- | --- | --- |
| `target_ns` | integer, may be negative | `time.target` minus the origin, in nanoseconds. |
| `interval_ns` | integer | `time.interval`. |
| `serial` | integer or null | The submission serial. Null when nothing was submitted. |
| `presented_ns` | integer or null | Display time minus the origin, in nanoseconds. Null when no display time is known, and when the reported time is before the dispatch. |
| `skipped` | boolean | The renderer skipped. |
| `dropped` | boolean | Explicit drop. |
| `cause` | string | The kind of the frame's cause, without the source location. |
| `next` | string or null | The kind of what this frame asked for next. |
| `input_ns` | integer | `phases.input`. |
| `annotations` | object | The attached names and values. Empty object when none. |

**TOOLKIT-36** The `frame` span and the four phase spans are written
only when the phases fit: `build_begin` is not before the dispatch, and
`build_begin` plus `build`, `layout`, `hash` and `paint` is not after
`begin`. Otherwise the draw keeps only its marker and render span. This
happens when the clock stood still (scripted host) or the measurement
began in the middle of a frame.

**TOOLKIT-37** The render span's `args` are six counters from
`RenderStats`: `draw_calls`, `instances`, `index_bytes`,
`index_list_reused`, `slot_bytes`, `atlas_bytes`.

**TOOLKIT-38** Track 2 is written after all draws. The draws that have a
display time are sorted by it. Draws that share a display time count as
one presentation. For each distinct display time, in order:

- from the second one on, an `X` span from the previous display time to
  this one, named `long presentation gap` when twice its length is at
  least three times the refresh interval, and `presentation interval`
  otherwise. The interval used is the larger of the two presentations'
  intervals, each taken as the largest among the draws that share that
  time. With interval 0 a gap is never long;
- then an `i` instant (scope `t`) named `presented` at the display time.

These spans include idle time. They do not measure GPU work.

**TOOLKIT-39** Track 3, with a budget, gets an `X` span from one display
time to the next when the pair is unambiguous: exactly one draw at each
of the two times, both with serials, the second serial greater than the
first, the first draw's interval not 0, and the two draws adjacent in
submission order. For this order a draw that was explicitly dropped or
skipped and has no display time is left out, and a draw with no report
keeps its place. The span is named `Over budget` when the first draw's
age, display time minus dispatch time, times 1000 is at least the budget
times its interval, and `Within budget` otherwise. Its `args` are
`serial`, `age_ns` and `interval_ns` of the first draw.

**TOOLKIT-40** Writing fails with an "inconsistent draw clock" error
when any draw's dispatch is before the origin, its `begin` is before its
dispatch, or its `end` is before its `begin`. Output errors are
returned. A report with no draws writes the metadata lines only.

**TOOLKIT-41** No application text enters the trace. Names are fixed
labels, a cause is its kind only, and annotation names are identifiers.

Example, built from the values of a toolkit test. One draw: dispatch at
the origin, target 10000 ns later, interval 10000 ns, build began 60 ns
after dispatch, phases build 3, layout 2, hash 1, paint 4 and input 5
ns, presenter call from 77 to 2016 ns, drawable acquired from 89 to 114
ns, command buffer from 114 to 151 ns, a commit stage reported outside
the call, serial 1, shown at 12999 ns, cause `input`, next `build`,
annotation `version` = 7. A second draw, serial 12001, dispatched at
12000 ns and shown at 16102 ns, is reduced to its display events here.

```text
{"traceEvents":[
{"ph":"M","pid":1,"tid":1,"name":"process_name","args":{"name":"ev-ui"}},
{"ph":"M","pid":1,"tid":1,"name":"thread_name","args":{"name":"UI thread"}},
{"ph":"M","pid":1,"tid":2,"name":"thread_name","args":{"name":"Display"}}
,{"ph":"i","s":"t","pid":1,"tid":1,"name":"Clock dispatch","ts":0.000,"args":{"target_ns":10000,"interval_ns":10000,"serial":1,"presented_ns":12999,"skipped":false,"dropped":false,"cause":"input","next":"build","input_ns":5,"annotations":{"version":7}}}
,{"ph":"X","pid":1,"tid":1,"name":"frame","ts":0.060,"dur":1.956}
,{"ph":"X","pid":1,"tid":1,"name":"build","ts":0.060,"dur":0.003}
,{"ph":"X","pid":1,"tid":1,"name":"layout","ts":0.063,"dur":0.002}
,{"ph":"X","pid":1,"tid":1,"name":"hash","ts":0.065,"dur":0.001}
,{"ph":"X","pid":1,"tid":1,"name":"paint","ts":0.066,"dur":0.004}
,{"ph":"X","pid":1,"tid":1,"name":"render","ts":0.077,"dur":1.939,"args":{"draw_calls":3,"instances":40,"index_bytes":96,"index_list_reused":true,"slot_bytes":64,"atlas_bytes":0}}
,{"ph":"X","pid":1,"tid":1,"name":"nextDrawable","ts":0.089,"dur":0.025}
,{"ph":"X","pid":1,"tid":1,"name":"command buffer","ts":0.114,"dur":0.037}
...
,{"ph":"i","s":"t","pid":1,"tid":2,"name":"presented","ts":12.999}
,{"ph":"X","pid":1,"tid":2,"name":"presentation interval","ts":12.999,"dur":3.103}
,{"ph":"i","s":"t","pid":1,"tid":2,"name":"presented","ts":16.102}
]}
```

The commit stage is absent because it lies outside the render call. The
3.103 us between the two display times is below 1.5 intervals (15 us),
so it is not a long gap. In the same test a later presentation 15.000 us
after the previous one is a `long presentation gap`: exactly 1.5
intervals counts as long.

More values pinned by toolkit tests:

- A draw whose build phase of 100 ns would run past its presenter call,
  which begins 77 ns after dispatch, has no `frame` span. Of five draws,
  four have one.
- A `target_ns` can be negative: a target 13 ns before the origin is
  written as `-13`.
- A dropped draw has `"dropped":true`, `"presented_ns":null`,
  `"next":null` and `"annotations":{}`. A skipped draw has
  `"skipped":true` and `"serial":null`.
- Two draws shown at the same time give one `presented` instant. When
  the later of them has interval 20000 ns, the 15 us before it is no
  longer a long gap.
- Age track, budget 2100, three draws with (serial, dispatch, shown,
  interval) = (1, 1000, 3099, 1000), (2, 2000, 6200, 2000),
  (3, 4000, 7200, 1000), times in ns: the spans are `Within budget` at
  ts 2.099 for 3.101 with `{"serial":1,"age_ns":2099,"interval_ns":1000}`
  and `Over budget` at ts 5.200 for 1.000 with
  `{"serial":2,"age_ns":4200,"interval_ns":2000}`. An age of exactly the
  budget is over. If draw 2 has no report there are no spans. If draw 2
  was explicitly dropped the first span lasts 4.101. If draw 2 is shown
  at the same time as draw 1, or after draw 3, there are no spans.
- A draw whose `end` is before its dispatch makes the writer fail.

## 12. How the old profiler used these values

**TOOLKIT-42** The old frame sample (see `frames-old.md`) was built from
the driver by polling after each frame event:

| Old sample field | Toolkit source |
| --- | --- |
| `number` | `FrameStats.frames` |
| `Build`, `Layout`, `Hash`, `Paint`, `Present` | `PhaseTimes.build`, `layout`, `hash`, `paint`, `render` |
| `Frame` | not from the toolkit: wall time measured around the frame event by the harness |
| `input_ns` | `PhaseTimes.input` |
| `presentation` | the outcome of TOOLKIT-14, with "none" stored as `Unreported` |
| `interval_ns` | `FrameTime.interval` of the frame event |
| `instances`, `draws` | `RenderStats.instances`, `draw_calls` |
| `gpu_ns` | `FrameStats.gpu_time`, or the presenter's GPU time after waiting |
| `viewport` | window size and scale read during build |
| `allocs`, `bytes`, `instructions` | not from the toolkit: a counting allocator and an OS counter read by the harness |
| the frame view's panel scopes | not from the toolkit: timers inside the application's own callbacks |

It used nothing of sections 8, 9 and 10 in the sample. The live view
showed the latency summary of section 9 on screen only. The draw trace
of section 11 was read back as a separate kind of recording.

## Weaknesses and open questions

What an app-agnostic frame recording needs that the toolkit does not
expose today:

1. A per-frame hook. Every value above is polled or needs a wrapper
   around the driver (TOOLKIT-2). An emitter that any application can
   switch on needs the toolkit to hand over one complete record when a
   frame ends, and a later update when display feedback arrives.
2. One record that joins everything. Today `FrameStats` has the phases
   and counters but no serial, no times on a clock and no "next";
   `Draw` has those but exists only under `perf`, only for one window
   per thread, and drops most of `FrameStats` (nodes, layers, text
   counts, image counts).
3. The frame's own wall time. `driver_ns` exists only in `Draw`. Without
   it a consumer has to time the frame event from outside, as the old
   harness did.
4. Phase start times. Phases are durations. Their position on the host
   clock is reconstructed from `build_begin` by assuming they ran end to
   end (TOOLKIT-28), and thrown away when the assumption fails
   (TOOLKIT-36). Phases are measured on one clock and placed on another.
5. Application-defined scopes. The toolkit has six fixed phases. An
   application cannot open a named span inside build or paint and have
   it recorded. The old profiler did this with private timers for its
   own panels, which is what made its log self-only. Annotations
   (TOOLKIT-27) are two integers per frame and exist only under `perf`.
6. GPU time per frame. The exposed value is "newest completed" without a
   serial (TOOLKIT-20).
7. Display feedback outside `perf` in a usable form. Without `perf` only
   the eight previous display times and the latency summary are
   reachable, and neither says which frame each time belongs to.
8. A stable cause vocabulary. Kinds are free strings, the documented
   list is incomplete, and some are internal callback names
   (TOOLKIT-9). The source location of a cause is not written to the
   trace.
9. Identity. Nothing names the application, the window, the build, the
   display or the clock epoch. The Chrome trace says process `ev-ui`,
   one window, and times relative to the first draw. Two traces cannot
   be aligned with each other or with a stack recording of the same run.
10. More than one window, and more than one thread. The measurement is
    one window per UI thread (TOOLKIT-24).
11. Unbounded or streamed recording. The measurement is a fixed buffer
    that stops accepting draws when full (TOOLKIT-25) and is written
    only after it is stopped.
12. Heap and instruction counts. They come from `ev-gauge`, need the
    counting allocator installed as the process allocator, and are not
    part of any toolkit record.
13. Idle periods. Nothing is recorded when no frame is drawn, so a
    consumer cannot tell "idle" from "not recording". The charter's
    principle that idle costs nothing needs idle to be visible.

Things that make the current values hard to use as they are:

14. Measuring changes the workload. The draw measurement forces every
    frame through the presenter (TOOLKIT-24), and the old harness forced
    it too. A recording meant for any application has to decide whether
    reused frames are recorded as such or forced.
15. `input` is attributed to the next frame, covers only four event
    kinds, and is outside the frame (TOOLKIT-5).
16. `render` mixes the presenter call with bookkeeping and with waits
    (TOOLKIT-7). `Draw.begin`..`Draw.end` is a second, slightly
    different measure of the same step on another clock.
17. Two percentile definitions are in use: the latency summary's
    (TOOLKIT-22) and the old profiler's nearest rank.
18. The trace's judgement rules are embedded in the writer: the 1.5
    refresh rule for a long gap and the age budget. The old profiler's
    reader applies its own 1.5 refresh rule to `target_ns`. The charter
    puts "presentation verdicts" in the frame recording crate, so the
    rule needs one home.
19. `presented_ns` is null both for "no report yet" and for "reported
    before dispatch" (TOOLKIT-35). The second case is lost.
20. Fields of `Draw` that the trace does not write: `driver_ns`,
    `browser_placement_ns`, the highlight, the atlas lock wait and
    uploaded bytes, the image and pending-upload fields of `RenderStats`,
    and the cause's source location.
21. `RenderTiming` stages use the native display timebase as a duration
    and are compared with host-clock times. That works on macOS, where
    the two are the same clock, and silently drops stages elsewhere.

Open questions:

22. Whether the emitter lives in ev-ui behind a feature, or always on
    with a cheap disabled path. The charter says gaps in ev-ui are fixed
    in ev-ui.
23. Whether the new recording replaces the Chrome trace writer or reads
    it. The charter's milestone 3 lists "the draw trace the toolkit
    already writes" as input.
24. Which clock the recording uses, and how it is related to the clock
    of `xctrace` and `perf` samples so that frames and stacks can be
    shown on one time axis.
