# Scale

What a large recording costs, measured, and the budgets that follow.
Large recordings have to stay fast, and the targets come from
measurement. `make scale` runs it; the numbers
below are from an Apple M-series laptop, release build, 2026-12-20.

## Measured

| recording | input | samples | paths | functions | decode | rate | memory | costs | costs again | top and tree |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| folded | 137 MiB | 250,000 | 287,035 | 5,931 | 216 ms | 633 MiB/s | 15 MiB | 3.3 ms | 3.0 ms | 0.16 ms |
| perf script | 133 MiB | 110,000 | 200,969 | 5,909 | 279 ms | 478 MiB/s | 8 MiB | 2.0 ms | 1.8 ms | 0.17 ms |
| at the limits | - | 3,900,000 | 1,899,949 | 50,000 | - | - | - | 53 ms | 22 ms for a tenth of the clock | 0.87 ms |

- The first two are synthetic text near the 256 MiB input limit: deep
  stacks drawn from one call tree, a few thousand functions, 16 threads
  in the perf case.
- "At the limits" is a profile built directly, as large as the default
  limits allow: 3.9 million samples on 16 tracks over 1.9 million call
  paths.
- `memory` is what the process's resident memory grew by while
  decoding, as `ps` reports it, with the input text still held.
- `costs` computes every path and function cost of the whole selection
  from nothing. `costs again` computes the same with the allocations
  kept, which is what a changed range does.
- `top and tree` is a 100-row function table plus a 1,000-row call tree
  from costs that exist.

More at the limits, measured later on the same machine under load
(the whole selection took 56 to 81 ms in those runs, so read them
against that, not against the 53 ms above):

| what | time |
| --- | --- |
| the flame graph of everything, from costs that exist | 28 to 41 ms |
| costs and flame graph of a ten-thousandth of the clock (390 samples) | 0.09 ms |
| costs of 7,200 windows, a hundredth of each frame of a minute at 120 Hz (38,994 samples on 16 tracks) | 8.5 to 9.8 ms |
| the coverage of those windows, from those costs | 1.8 ms |

## What it says

1. Decoding is bound by the text, not by the model: around 500 MiB/s.
   The largest input opens in about half a second.
2. A profile is small next to its text: a tenth or less.
3. Answers from existing costs are far inside a frame (0.9 ms at the
   limits against 8.3 ms).
4. Computing costs of a wide selection is not. At the limits a tenth
   of the clock takes 22 ms and the whole selection 53 ms, three to
   seven frames at 120 Hz, and the flame graph of everything as much
   again. For a text-sized recording it is 2 to 3 ms, inside a frame
   but most of the 4 ms a frame of the viewer may spend on the CPU.
5. A small range is cheap. The costs follow the samples of the
   selection and the call paths they and their callers are on: a
   ten-thousandth of the clock at the limits takes 0.09 ms. Before
   that it took about 5 ms, whatever the range, for passes over every
   call path of the recording (clearing, adding up, ordering
   children). When the selection holds at least half as many samples
   as the recording has paths, the pass over every path is still the
   faster one and is the one taken.

6. Many windows cost more than their samples. `--during` on a phase
   of every frame is thousands of windows on every selected track. Each
   is looked for forward from the one before it, with a step that
   doubles: 7,200 windows on 16 tracks take 9 ms. A bisection of the
   whole track for each window took 16 to 18 ms, and their coverage 4 ms
   in place of 1.8 ms. It is still more than a frame: the viewer
   computes it off the frame path, as it does every change of
   selection.

The first measurement had these at 65 ms, 166 ms and 6 ms. Most of it
was a depth-first walk that folded paths into functions. Whether a path
is the outermost one that ends in its function is a fact of the
recording, so it is now found once when the recording is finished
(41 ms at the limits) and the fold is part of a linear pass.

## A selection of every width

Warm costs and flame graph of a random range of each width, on three
recordings at the limits (3.9 million samples on 16 tracks, 1.9 million
call paths): the one `make scale` builds (deepest path 31), a deep one
(chains down to depth 1,000) and a broad one (depth 6). Each cell is
p50 / p95 over 200 selections, 60 for a tenth and 15 for everything.
The machine carried other load, so the widest rows are above the single
runs in the table at the top.

| Recording | Selection | Samples | Active paths | Costs | Flame graph |
| --- | --- | --- | --- | --- | --- |
| mixed | 0.01% of the clock | 390 | 3,358 | 0.18 / 0.26 ms | 0.01 / 0.02 ms |
| | 1% | 39,000 | 153,429 | 4.9 / 6.4 ms | 1.3 / 2.2 ms |
| | 10% | 390,000 | 727,990 | 24 / 28 ms | 11 / 13 ms |
| | everything | 3,900,000 | 1,772,266 | 85 / 97 ms | 35 / 40 ms |
| | 0.01%, the first after everything | 390 | 3,219 | 0.73 / 0.84 ms | 0.02 / 0.02 ms |
| | everything, a focus on one function | 585 | 997 | 5.4 / 5.6 ms | 0.00 / 0.01 ms |
| deep | 0.01% of the clock | 390 | 61,043 | 1.6 / 2.1 ms | 0.16 / 0.28 ms |
| | 1% | 39,000 | 648,663 | 11 / 13 ms | 3.0 / 6.0 ms |
| | 10% | 390,000 | 1,124,978 | 18 / 20 ms | 5.8 / 9.0 ms |
| | everything | 3,900,000 | 1,818,688 | 42 / 46 ms | 12 / 13 ms |
| | 0.01%, the first after everything | 390 | 63,247 | 1.8 / 2.2 ms | 0.13 / 0.22 ms |
| | everything, a focus on one function | 35,763 | 34,223 | 7.0 / 7.3 ms | 0.17 / 0.19 ms |
| broad | 0.01% of the clock | 390 | 1,553 | 0.13 / 0.15 ms | 0.00 / 0.00 ms |
| | 1% | 39,000 | 85,835 | 4.0 / 4.2 ms | 0.7 / 0.8 ms |
| | 10% | 390,000 | 499,932 | 19 / 21 ms | 5.9 / 6.7 ms |
| | everything | 3,900,000 | 1,690,256 | 76 / 82 ms | 23 / 25 ms |
| | 0.01%, the first after everything | 390 | 1,549 | 0.69 / 0.76 ms | 0.01 / 0.01 ms |
| | everything, a focus on one function | 211 | 311 | 4.7 / 5.5 ms | 0.00 / 0.00 ms |

- The costs follow the active paths, not the width alone. On the deep
  recording 390 samples are on 61,000 paths, and take 1.6 ms.
- The first narrow selection after a wide one also forgets the wide
  one: 0.7 ms in place of 0.2 ms. It is paid once.
- A focus on one function across the whole clock takes 5 to 7 ms: every
  sample is still read and asked of the filter, and the paths of the
  few that pass are all that is added up. The choice between the two
  passes goes by the samples that were kept. Making the filter's mask
  is 1.4 to 2.4 ms more, once per filter.
- Memory is the same for the three: 314 MiB resident when the recording
  is built, a peak of 354 to 359 MiB. The costs of everything fit in
  what the builder gave back; the flame graph of everything adds 18 to
  35 MiB.

A tenth of the clock is the first width that does not fit in a frame.

## Budgets

Checked by `make scale`, an order of magnitude under what was measured,
so that a slow machine passes and a quadratic change does not.

| What | Budget |
| --- | --- |
| Decode rate of a text format | above 50 MiB/s |
| Memory a profile adds | below the size of its text |
| Costs of a text-sized recording, allocations kept | below 100 ms |
| Costs at the limits, from nothing | below 2 s |
| Flame graph of everything at the limits | below 2 s |
| Costs and flame graph of a ten-thousandth of the clock at the limits | below 2 ms |
| Costs of 7,200 windows at the limits | below 100 ms |
| Function table and call tree at the limits | below 50 ms |
| Costs or flame graph of everything at the limits, after it is told to stop | ends within 4 ms |
| A frame of a drag at the limits (ask, take, draw at 1536 px), the worker computing | 99th percentile below 4 ms, the worst below 8.3 ms |
| Asking and taking, of that frame | below 0.5 ms |
| Scenes shown in 240 frames of that drag | at least 20 |

## Consequences for the viewer

The 120 Hz gate means no frame may compute costs for a large recording.
Two things follow for the viewer, and one for the core:

- A change of range or filter computes costs off the frame path and
  swaps the result in. Frames in between draw the costs they have.
  `evp_chart::scene` is that: a worker thread computes the scene of
  the newest scope (costs, flame graph, coverage), and a frame asks,
  takes what is ready and draws what it has. A scope that waits gives
  way to a newer one; the one that runs is finished, so that scenes
  keep coming while the user drags, or given up when the change makes
  it worthless. Dragging a tenth of the clock across the recording at
  the limits for 240 frames at 120 Hz showed 72 scenes, one every 27
  ms. A frame took 2.1 ms at the 99th percentile and 2.7 ms at the
  worst, of which asking and taking are a microsecond. Three scenes
  rotate between the frames and the worker and none is made after
  that. At the limits they add 230 to 245 MiB beside the 314 MiB of
  the recording: each holds costs for every call path. That is the
  price of a frame that never waits and never allocates, and it
  follows the call paths: a tenth of them is a tenth of it.
- Pan, zoom, scroll and hover never change costs. They read them.
- A small range is cheap in the core (item 5 above). A wide one is
  not, so the viewer gives up the work that a newer question replaced:
  `Costs::rebuild_unless` and `Flame::rebuild_unless` ask whether they
  are stopped once for every 4,096 samples, paths or bars, in every
  stage: the last one of a cost rebuild, which puts the children of
  each path in order, is 22 of the 46 ms. Told to stop at every half
  millisecond of their course at the limits, the costs of everything
  ran on for 0.8 ms at the worst and the flame graph for 0.1 ms. Asking
  costs nothing that the runs above can show: the costs of everything
  took 47.0 ms without it and 46.6 ms with it, the best of six runs.

Still to measure: recordings of real programs in every format
(Instruments exports are the largest in practice), and the JSON and XML
decoders at the limits.
