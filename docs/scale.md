# Scale

What a large recording costs, measured, and the budgets that follow.
The charter asks that large recordings stay fast and that targets come
from measurement before the storage layout is fixed. This is that
measurement for the headless core. `make scale` runs it; the numbers
below are from an Apple M-series laptop, release build, 2026-12-20.

## Measured

| recording | input | samples | paths | functions | decode | rate | memory | costs | costs again | top and tree |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| folded | 137 MiB | 250,000 | 287,035 | 5,931 | 214 ms | 638 MiB/s | 16 MiB | 6.4 ms | 5.9 ms | 0.15 ms |
| perf script | 133 MiB | 110,000 | 200,969 | 5,909 | 265 ms | 502 MiB/s | 7 MiB | 4.2 ms | 3.8 ms | 0.16 ms |
| at the limits | - | 3,900,000 | 1,899,949 | 50,000 | - | - | - | 166 ms | 65 ms for a tenth of the clock | 0.88 ms |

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

## What it says

1. Decoding is bound by the text, not by the model: around 500 MiB/s.
   The largest input opens in about half a second.
2. A profile is small next to its text: a tenth or less.
3. Answers from existing costs are far inside a frame (0.9 ms at the
   limits against 8.3 ms).
4. Computing costs is not. At the limits a new range takes 65 ms and
   the whole selection 166 ms, eight to twenty frames at 120 Hz. The
   time goes to work that is proportional to the number of call paths
   in the recording (clearing, ordering children, folding functions),
   not to the samples in the range.

## Budgets

Checked by `make scale`, an order of magnitude under what was measured,
so that a slow machine passes and a quadratic change does not.

| What | Budget |
| --- | --- |
| Decode rate of a text format | above 50 MiB/s |
| Memory a profile adds | below the size of its text |
| Costs of a text-sized recording, allocations kept | below 100 ms |
| Costs at the limits, from nothing | below 2 s |
| Function table and call tree at the limits | below 50 ms |

## Consequences for the viewer

The 120 Hz gate means no frame may compute costs for a large recording.
Two things follow for the viewer milestone, and one for the core:

- A change of range or filter computes costs off the frame path and
  swaps the result in. Frames in between draw the costs they have.
- Pan, zoom, scroll and hover never change costs. They read them.
- The core should make a small range cheap: cost proportional to the
  call paths that the range touches, not to all of them. Open.

Still to measure: recordings of real programs in every format
(Instruments exports are the largest in practice), and the JSON and XML
decoders once they exist.
