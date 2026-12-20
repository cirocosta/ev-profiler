# The profile model

What a recording becomes once it is read, and what can be asked of it.
Rules carry ids so tests can cite them. `ev-profile` implements this file.

## Vocabulary

| Term | Meaning |
| --- | --- |
| Profile | One recording: symbols, call paths, tracks, a clock, notes. Immutable once built. |
| Symbol | A function or named event: `name`, `module`, `file`, `line`. |
| Call path | A chain of symbols from the outermost caller to a leaf. Paths are interned as a tree: a path is its parent path plus one symbol. |
| Track | One series of measurements: a thread, an event lane, or one value type of a profile. |
| Sample | One measurement on a track: a position, a weight, a call path. |
| Mark | A named instant on a timed track. It has no weight. |
| Note | A sentence for the reader about how the recording was read. |
| Tick | One nanosecond on the recording clock, counted from the origin. |

## Symbols

- **SYM-1** A symbol is identified by all four fields together. Two symbols
  with the same name in different modules, files or lines are distinct.
- **SYM-2** `name` is not empty after trimming. `module` and `file` may be
  empty and `line` may be 0. Each means "not known".
- **SYM-3** `module` is the unit of code the symbol belongs to: a binary
  image, a library, a script, or an event category. `file` and `line`
  locate the definition of the function, not the line that was running.
- **SYM-4** An importer may give a symbol a private discriminator so that
  two source files with the same display path stay distinct within one
  import. The discriminator is not part of the finished profile.
- **SYM-5** Names are stored as given. Demangling is the importer's job
  and happens before the name is interned, so two mangled names that
  demangle to the same text are one symbol.

## Call paths

- **PATH-1** The root path is empty and has depth 0. Every other path has
  a parent and one symbol, and depth = parent depth + 1.
- **PATH-2** Interning the same parent and symbol twice returns the same
  path. A path's id is larger than its parent's id.
- **PATH-3** Recursion is kept. `a > a` and `a` are different paths.
- **PATH-4** Depth is limited (default 1024). Extending a path at the
  limit is an error.

## Tracks

A track has a name, a kind, a unit and optionally an event.

| Kind | A sample means | Position | Weight |
| --- | --- | --- | --- |
| `intervals` | The leaf of this path ran exclusively for this span. | Start tick. | Length in ticks. |
| `points` | This path was observed at this instant. | The tick. | Statistical cost in the track's unit. |
| `aggregate` | This path accumulated this much. There is no clock. | Sum of earlier weights, in input order. | Cost in the track's unit. |

| Unit | Weight is |
| --- | --- |
| `time` | Nanoseconds. |
| `samples` | Observations. |
| `bytes` | Bytes. |
| `count` | Occurrences of something else, such as objects or events. |

- **TRACK-1** An `intervals` track has unit `time`.
- **TRACK-2** A track's name is not empty after trimming.
- **TRACK-3** The event names what was counted when the unit alone
  does not say: a hardware or software counter of a sampling profiler
  (`cycles:u`), or one value type of a profile (`alloc_space`). Tracks
  of different events never mix.
- **TRACK-4** A track may say which thread and process it belongs to
  (`tid`, `pid`, process name). Importers fill what the format states.
- **TRACK-5** A sample has a non-root path and a weight above zero.
- **TRACK-6** A track's total is the sum of its sample weights. A total
  that does not fit 64 bits is an error.
- **TRACK-7** Marks exist only on timed tracks (not `aggregate`). A mark's
  label is a symbol.
- **TRACK-8** A timed track may carry thread CPU deltas: for each sample,
  the CPU time the thread used since the previous sample, or "missing".
  A measured zero is not missing. The column also records the raw sum the
  format reported and how many values were missing.
- **TRACK-9** After building, tracks with neither samples nor marks are
  dropped. A profile with no tracks left is an error.
- **TRACK-10** An importer may name one track as preferred: the one the
  format itself would show first. If that track is dropped, the profile
  has no preferred track.

## The clock

- **CLOCK-1** All timed tracks of a profile share one clock.
- **CLOCK-2** The origin is the earliest tick among all samples, marks
  and declared clock ticks (CLOCK-5). Building subtracts it from every
  position, so the recording starts at tick 0. The profile keeps the
  origin so that output can state the original time.
- **CLOCK-3** Timed samples and marks are sorted by position. Equal
  positions keep input order. Thread CPU deltas move with their samples.
- **CLOCK-4** The duration is the largest end among timed tracks: for a
  point or mark, its tick + 1; for an interval, its end. Declared clock
  ticks extend it the same way as points.
- **CLOCK-5** An importer can declare a tick that carries no cost, such
  as a sample without a stack, so the clock still covers it.
- **CLOCK-6** Intervals on one track do not overlap. An overlap is an
  error at build time.
- **CLOCK-7** A position at the last representable tick is valid as an
  origin. A position that leaves no room for tick + 1 after rebasing is
  an error.
- **CLOCK-8** An `aggregate` track has its own axis from 0 to its total,
  in units of weight. It is not on the clock.

## Limits

Each has a default that callers can change. Reaching one is an error that
names the limit and its value.

| Limit | Default |
| --- | --- |
| Samples plus marks, per profile | 4,000,000 |
| Symbols | 500,000 |
| Call paths | 2,000,000 |
| Depth | 1,024 |
| Tracks | 8,192 |
| Bytes in one symbol or track name | 64 KiB |
| Bytes of all names together | 64 MiB |
| Notes | 32, each at most 4,096 bytes; more are dropped silently |

- **LIMIT-1** Limits are checked as data arrives, before memory for it
  is committed.
- **LIMIT-2** The defaults are provisional. Milestone 1 sets them from
  measurement of real recordings.

## Selections

A selection is what every question is asked of: some tracks, a range,
and optionally windows inside the range.

- **SEL-1** A selection names one or more tracks. They must agree in
  kind, unit and event. A single track is always valid.
- **SEL-2** On timed tracks the range is half-open, in ticks. Without a
  range, the selection covers the whole clock (0 to the duration), even
  for a track that starts late or ends early.
- **SEL-3** A requested range is clipped to the clock at its end. A range
  that is empty after clipping is an error.
- **SEL-4** On an `aggregate` track the range is in units of weight,
  along that track's own axis, and is clipped the same way. A selection
  of several aggregate tracks covers each in full and takes no range. A
  caller that speaks in time refuses a time range for such a track.
- **SEL-5** A point belongs to the range that contains its tick. At a
  shared boundary it belongs only to the range on its right.
- **SEL-6** An interval or an aggregate sample contributes only the part
  of its weight that lies inside the range.
- **SEL-7** A point contributes all of its weight or none. Its weight
  never widens or narrows its position.
- **SEL-8** Selecting several tracks adds their contributions. Positions
  stay on the shared clock. No order or disjointness is required. A
  track cannot be named twice, and the tracks' totals together must fit
  64 bits.
- **SEL-9** A track's extent is where its own content lies: from its
  first sample or mark to the end of its last (tick + 1 for points and
  marks). It is reported, not used as the default range.

- **SEL-10** A selection of timed tracks may be narrowed to windows:
  half-open ranges of ticks. Costs are asked of the windows together,
  as if the clock held nothing else. Tracks without a clock take no
  windows.
- **SEL-11** Windows are normalized when they are given. An empty
  window is dropped. Windows are put in order of start. Windows that
  overlap become one; windows that only touch stay apart. Each window
  is cut to what the selection already covers: its range, and the
  windows of an earlier narrowing. A window of which nothing is left is
  dropped and counted as outside. When no window is left the narrowing
  is an error.
- **SEL-12** A sample contributes to a narrowed selection what it
  contributes to each window by SEL-5 to SEL-7, added up. A mark counts
  when a window holds its tick.
- **SEL-13** A sample counts once in the number of samples, however
  many windows it reaches into.

## Coverage

Windows usually come from one source (frames, spans, a list of ranges)
and are asked of another (samples). Coverage says how much of the
windows the selected tracks recorded, so that an answer from few
samples is not read as an answer from many.

- **COVER-1** For one window, a selection holds the samples of its
  tracks that touch the window (SEL-5 to SEL-7) and their weight inside
  it.
- **COVER-2** Coverage is counted before the filter of the selection. A
  filter says which stacks are asked about, not what was recorded.
- **COVER-3** Each window of the selection is one of:
  - sampled: the tracks hold at least one sample in it;
  - empty: they hold none, and the window touches the stretch from the
    first sample to the end of the last sample of the selected tracks
    together. Marks are not part of that stretch: an application can
    leave one long after the recorder of the samples stopped;
  - unrecorded: they hold none, and the window lies before that first
    or after that last sample. The recorder was not running, or the
    thread did nothing it could sample.
- **COVER-4** Coverage also gives the number of windows, their length
  together, the windows dropped as outside (SEL-11), and the samples
  and weight held. A sample that reaches into two windows is one sample
  (SEL-13), so the samples held and the samples of the selection are
  the same number when there is no filter. Where the tracks are `points` of unit `time`, weight
  over length is the share of the windows that the samples stand for. A
  thread that runs through a window gives about 100%; above 100% is
  the grain of the sampler at the edges.

## Occurrences

A span is a name on the paths of an `intervals` track: a frame, a phase,
a signpost interval, a duration event. An occurrence is one time it was
open. Occurrences are where windows come from when the question is
"what ran during X".

- **OCCUR-1** An occurrence of a span on one track is a longest run of
  samples in which every path has a frame that matches the span, and
  each sample starts at the tick where the one before ends. The run
  covers the span's own time and the time of what was open inside it.
- **OCCUR-2** Two occurrences that touch are one. The model keeps what
  was innermost at each tick and not where a span was closed and opened
  again, so the two cannot be told apart.
- **OCCUR-3** Occurrences of a set of tracks are numbered from 1 in
  order of start; of two that start together, the one on the track
  named first.
- **OCCUR-4** The label of an occurrence is the label of the first mark
  on its track at its first tick, when there is one. Importers put
  there what the recording says of this one occurrence, such as a
  frame's serial.
- **OCCUR-5** A choice keeps the occurrences that satisfy all of: one
  of the given numbers; at least a given length; a label equal to a
  given text. Of those it then keeps a given count of the longest, the
  earlier of two that are equally long. The result is in order of
  start.

## Costs

- **COST-1** Each sample contributes its selected weight once, to its
  own path, as that path's self cost.
- **COST-2** A path's total cost is its self cost plus the totals of its
  children.
- **COST-3** The selection total is the root's total. It equals the sum
  of all self costs.
- **COST-4** A path's children are listed by total, largest first, then
  by id. Paths with a zero total are not listed.
- **COST-5** A function's self cost is the sum of the self costs of all
  paths that end in its symbol.
- **COST-6** A function's total cost counts a sample once, however often
  the function appears on the path. It is the sum of the totals of its
  outermost occurrences.
- **COST-7** The function list holds every symbol with a nonzero total,
  including pure callers. Default order: self largest first, then total
  largest first, then id.
- **COST-8** The sum of all functions' self costs equals the selection
  total.
- **COST-9** The function list can also be ordered by total (then self,
  then id) or by name (then module, file, line and id).
- **COST-10** Costs can be computed per group of functions, for any
  grouping of the functions that have a cost: by module, or by name and
  module across the lines of one function. A group's self cost is the
  sum of its functions'. A group's total counts a stack once, however
  many of the group's functions the stack holds, as COST-6 does for one
  function under recursion.

## Callers

The bottom-up view starts from where cost was observed and walks out.

- **CALL-1** Its first level has one row per function with self cost,
  weighted by that self cost.
- **CALL-2** Under a row, the next level groups the same samples by the
  symbol one step further from the leaf. A row's weight is the sum of
  the self costs of the leaves it covers.
- **CALL-3** A sample whose path ends at that step adds no row. Its
  weight stays on the parent row.
- **CALL-4** Rows at one level are listed by weight, largest first, then
  by symbol id.
- **CALL-5** A recursive caller is a row like any other. It carries only
  the weight of the leaves below it.

## Filters

- **FILT-1** A selection can be narrowed to samples whose path contains
  a matching symbol (focus), and can drop samples whose path contains a
  matching symbol (ignore).
- **FILT-2** A filtered selection keeps the unfiltered total and sample
  count, so output can state the share that the filter kept.

## Differences from the old model

- A symbol had `name` and a free-form `detail`. It now has `module`,
  `file` and `line`, so output can group and match by module.
- Combining tracks made a temporary track and required disjoint times,
  no marks and no CPU deltas. A selection now names several tracks
  directly (SEL-8).
- Demangling ran after interning, so two legacy Rust symbols that differ
  only in their hash were two rows with the same name (SYM-5).
- Draws of a toolkit trace were a field of the profile. They belong to
  the frame recording crate.
- Limits were constants. They are now values.

## Open questions

- Interval tracks keep exclusive segments only. A span that was
  interrupted by children cannot be listed as one instance with its full
  duration. The frame recording work needs instances; decide there
  whether the model stores them.
- Whether thread CPU deltas should become a second weight on the sample
  instead of a side column.
