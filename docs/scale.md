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

## Consequences for the viewer

The 120 Hz gate means no frame may compute costs for a large recording.
Two things follow for the viewer, and one for the core:

- A change of range or filter computes costs off the frame path and
  swaps the result in. Frames in between draw the costs they have.
- Pan, zoom, scroll and hover never change costs. They read them.
- A small range is cheap in the core (item 5 above). A wide one is
  not, and has no way to be cancelled yet: the viewer needs that
  before it computes costs while the user drags.

Still to measure: recordings of real programs in every format
(Instruments exports are the largest in practice), and the JSON and XML
decoders at the limits.
