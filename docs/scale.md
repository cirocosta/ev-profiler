# Measuring scale

Profile import, analysis and drawing-list construction have different cost drivers. A fast cached query does not imply a fast first import, and a fast drawing-list computation does not prove native presentation cadence.

## Run the test

```sh
make scale
```

This runs the ignored release-mode [`large_recordings` test](../crates/import/tests/scale.rs). It creates synthetic recordings: 137 MiB of folded stacks, 133 MiB of perf-script text, and a directly built large model containing 3.9 million samples, roughly 1.9 million call paths, 50,000 functions and 16 tracks. The text fixtures are deliberately deep and share call prefixes. No external profile or display is needed.

The test measures import throughput and memory, first and warm cost computation, ranked queries, flame layout, window coverage, cancellation, drawing lists and concurrent scene preparation. The output contains enough detail to compare repeated runs. Use a quiet machine and the same toolchain and build profile for comparisons. When comparing revisions, use separate Cargo target directories and verify the two executable hashes; archive checkouts preserve source timestamps, and an existing target directory can otherwise reuse an older build.

## Results from a known revision

Measured Dec 25, 2026, at the code revision `3db518d00128dcb78d631b08d131f394e9519d31`, Rust 1.99.1, locked release build. One successful `make scale` run on each of an Apple Silicon Mac and an x86_64 Linux host; these are observations, not a statistical baseline or a performance promise. Other work may affect the machines. Memory is process resident-memory growth measured by the test with the input text still held, not peak allocation.

| Workload | macOS | Linux |
| --- | ---: | ---: |
| Folded text decode, 137 MiB | 159 ms / 858 MiB/s | 458 ms / 298 MiB/s |
| Perf text decode, 133 MiB | 139 ms / 957 MiB/s | 394 ms / 339 MiB/s |
| Model memory growth (folded / perf text) | 16 / 10 MiB | 9 / 7 MiB |
| Large model, whole-selection costs | 47.0 ms | 201.4 ms |
| Large model, warm costs for 10% range | 17.4 ms | 64.9 ms |
| Table and tree from existing costs, large model | 0.15 ms | 0.40 ms |
| Whole flame graph from existing costs | 26.7 ms | 93.8 ms |
| Costs and flame for 0.01% clock range | 0.083 ms | 0.326 ms |
| Costs across 7,200 windows (38,994 samples) | 6.08 ms | 27.31 ms |
| Coverage of those windows | 1.40 ms | 5.70 ms |
| 1536 px drawing list, full view (median of 20) | 0.711 ms | 1.471 ms |
| Same drawing list, panning at 10x (median of 20) | 0.364 ms | 0.743 ms |
| Cancellation latency, worst observed costs / flame | 0.67 / 0.13 ms | 2.21 / 0.30 ms |
| Simulated 240-frame drag, CPU frame p99 / worst | 2.07 / 3.60 ms | 3.20 / 3.30 ms |
| Ready scenes adopted in simulated drag | 72 | 23 |
| Worker plus three scene buffers, RSS increase | 227 MiB | 368 MiB |

The simulated drag issues a selection request and draws a ready scene on an 8.333 ms cadence. Its CPU frame time is ask, take and drawing-list construction at 1536 px; it does **not** include GPU rendering, window events or display presentation. Scene replacement took 26.1 ms on Mac and 83.6 ms on Linux in these runs. The frame can keep drawing the previous scene while the worker computes.

## Paired macOS recheck

Measured Dec 30, 2026, on one Apple Silicon Mac with Rust 1.99.1 and locked release builds, comparing the documented Dec 25 revision `3db518d00128dcb78d631b08d131f394e9519d31` (A) with `fb047e9614c9c0121cb50f800bcf9d2f0033371b` (B). The scale test source is byte-identical between revisions. Four runs per revision, in sequential ABBA then BAAB order with separate build targets and verified distinct binaries; medians of four runs with observed min–max ranges (not confidence intervals), except rows explicitly labeled worst. All eight runs passed the existing gates without changes.

| Workload | A median [range] | B median [range] |
| --- | ---: | ---: |
| Folded text decode (ms) | 160.5 [160–169] | 157 [157–158] |
| Perf-script text decode (ms) | 141 [138–147] | 102.5 [101–103] |
| Model RSS growth, folded / perf (MiB) | 22.5 [22–23] / 18 [18–18] | 22 [22–22] / 16 [16–16] |
| Large model finish (ms) | 43 [42–44] | 37.5 [37–38] |
| Whole-selection costs (ms) | 48.9 [48.6–49.5] | 48.7 [48.4–49.2] |
| Warm 10% range costs (ms) | 17.1 [17–18.1] | 17.5 [16.8–17.6] |
| Whole flame graph (ms) | 27.2 [25.5–40.5] | 26.5 [26.3–27.1] |
| 0.01% range costs and flame (ms) | 0.0815 [0.078–0.083] | 0.081 [0.079–0.085] |
| Costs across 7,200 windows (ms) | 5.96 [5.87–6.00] | 5.98 [5.86–6.76] |
| Coverage of those windows (ms) | 1.45 [1.42–1.46] | 1.46 [1.44–1.60] |
| Full drawing list (ms) | 0.728 [0.710–0.737] | 0.751 [0.747–0.927] |
| Panning drawing list (ms) | 0.369 [0.366–0.372] | 0.369 [0.362–0.401] |
| Worst cancellation, costs / flame (ms) | 1.14 / 0.15 | 1.15 / 0.14 |
| Simulated drag CPU frame p99 (ms) | 2.08 [2.02–2.10] | 2.06 [1.96–2.09] |
| Worst simulated CPU frame (ms) | 2.67 | 2.60 |
| Scenes adopted during drag | 72 [72–72] | 72 [70–72] |
| Worker plus three scene buffers, RSS growth (MiB) | 277 [277–277] | 277 [277–294] |

Perf-script decode took about 27% less time at the median (141 to 102.5 ms). Folded decode and large-model finish also improved without overlapping ranges; perf-script model RSS growth was 16 MiB instead of 18 MiB in every run. Selection, panning and drag CPU timings were broadly stable. Full drawing-list construction was slower in every B run than in any A run (about 3% or 0.023 ms at the median, with identical bar counts). One B run adopted 70 scenes rather than 72, and reported 294 MiB rather than 277 MiB; four runs per revision cannot establish whether that difference is revision-related. An isolated repeat of the same drawing-list function, after building the same large profile and whole flame layout but without the other scale phases, yielded full-view medians 0.710 → 0.714 ms and panning 0.354 → 0.355 ms (28 groups of 20 CPU frames per revision; identical 11,716 / 8,319 bar counts). The larger drawing-list shift did not reproduce in isolation. No native window, GPU execution or physical display-presentation timing is measured here. The older Linux observation remains useful, but was not repeated in this comparison.

## What the gates enforce

The following limits are the regression checks, not goals for normal sample sizes. See the test source for exact assertions.

| Measurement | Gate |
| --- | --- |
| Text decode | > 50 MiB/s |
| Model RSS growth | Below input text bytes |
| Warm costs, text-sized recording | < 100 ms |
| Whole large-model costs and flame layout | < 2 s each |
| Narrow 0.01% selection costs and flame layout | < 2 ms |
| Costs for 7,200 windows | < 100 ms |
| Table plus tree, large model | < 50 ms |
| Cancellation of whole costs or flame layout | < 4 ms |
| Simulated drag CPU frame | p99 < 4 ms; worst < 8.3 ms |
| Scene request/adoption in that frame | < 0.5 ms |
| Ready scenes adopted during simulated 240-frame drag | ≥ 20 |

These checks catch large regressions, but architecture and hardware matter. Compare distributions, memory, actual answers and hot stacks when changing a hot path. A native rendering change needs separate visible-window measurements including GPU and presentation feedback.

## Why selection is separate from the viewport

At 120 Hz a whole refresh interval is about 8.33 ms. Wide queries in the table above cannot fit on that path. The scene worker runs outside the frame path and hands over current completed results. A pending request can be replaced by a newer scope; obsolete computations can stop cooperatively. See [`evp-chart::scene`](../crates/chart/src/scene.rs) and the analysis [`Costs`](../crates/analysis/src/cost.rs) implementation. Retaining reusable scenes trades memory for avoiding repeated allocation and blocking at adoption.

Wide child and function sorts use an interruptible integer partition, with comparison-sort leaves and cancellation checks between bounded blocks. Smaller sorts retain the stock comparison path. The measured crossover is architecture-dependent: Apple Silicon macOS retains stock sorts through 131,072 IDs, while other targets use the wide path above 16,384. These are empirical cutoffs, tested against both contiguous and strided cost IDs, not wall-clock guarantees under OS scheduling. A change to either cutoff should be checked against cancellation latency, whole-rebuild throughput and exact cost order.

Pan, zoom and hover change the view of a scene without recomputing costs. A change in selection or stack filter changes the data instead. Keep those actions separate and measure both. To profile a benchmark itself, use [the recording tutorial](getting-started.md#capture-your-own-program), with the exact release executable and workload.
