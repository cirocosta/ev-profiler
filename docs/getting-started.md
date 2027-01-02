# Investigate a performance recording

Start with an existing recording. The repository includes real profiles used by importer tests, so you can follow the same steps without access to a particular recorder.

Build from the repository root and use the resulting binary:

```sh
cargo build --locked --release
EVP=./target/release/ev-profiler
PROFILE=crates/import/tests/fixtures/pprof/cpu.pprof
$EVP "$PROFILE"
$EVP top "$PROFILE" --limit 5
$EVP tree "$PROFILE" --limit 10
```

The header lists tracks and identifies the selected one. A track is a set of measurements with a unit and a meaning; CPU time, allocation bytes and sample counts are different measurements and must not be added indiscriminately. In the shipped Go CPU profile the default CPU track contains 108 stacks with 1.75 s of sample weight.

`top` ranks functions. **Own** cost belongs to the function at the end of a sampled stack. **Total** includes stacks passing through that function; rows may overlap, so adding total costs is generally not meaningful. `tree` shows how callers lead to the work instead of flattening all contexts into one row. Use `callers` to go in the opposite direction, or `stacks` for entire sampled stacks.

## Investigate allocation volume versus retained memory

The shipped Go allocation profile records four measurements of the same
workload. First inspect its tracks, then compare allocation count with
bytes still in use:

```sh
ALLOCS=crates/import/tests/fixtures/pprof/allocs.pprof
$EVP summary "$ALLOCS" --limit 3
$EVP top "$ALLOCS" --track 1 --limit 3
$EVP top "$ALLOCS" --track 4 --limit 3
```

The default track (2, `alloc_space`) records 193.31 MiB of allocated bytes;
`main.order` accounts for 183.28 MiB. Track 1 (`alloc_objects`) records
3,866 allocations, of which `main.allocate` accounts for 1,995. Track 4
(`inuse_space`) records 7.87 MiB still in use, of which `main.allocate`
accounts for 7.83 MiB.

These are sampled, estimated allocation measurements, not process RSS.
In-use bytes at the capture point do not establish a memory leak. Choose
the track that answers your question: reducing allocation churn and
reducing retained memory may require different changes.

## Investigate only expensive paint intervals

A second recording contains CPU samples and named intervals from a small drawing workload. Inspect the intervals, then select only paints lasting at least four milliseconds:

```sh
FRAMES=crates/import/tests/fixtures/instruments/frames.xml.gz
$EVP spans "$FRAMES"
$EVP top "$FRAMES" --during paint --longer 4ms --limit 5
```

The shipped recording contains 120 paint intervals. Twelve qualify, covering 108.01 ms; their selected samples weigh 108.00 ms. `spin` accounts for 100 ms of own sample cost (92.59% of the selection). The intervals measure duration; the sampled CPU weights estimate where execution spent time. Neither number is a physical display-latency measurement.

```mermaid
flowchart LR
    A[Recording] --> B[Select measurement track]
    B --> C[Intersect selected time windows]
    C --> D[Rank the selected stack weights]
    D --> E[Text, JSON or Markdown]
```

See [the model](model.md) for selection, overlap and weighting rules, including what changes for recordings that contain aggregate stacks rather than timestamps.

## Compare two time ranges

To investigate changes within one recording, use the same file twice and
give the first selection its own range:

```sh
$EVP diff "$FRAMES" "$FRAMES" --before-range 0ms..400ms --range 400ms..800ms --sort share --limit 3
$EVP diff "$FRAMES" "$FRAMES" --before-range 0ms..400ms --range 400ms..800ms --sort weight --limit 3
```

The selections have equal clock duration but different sampled weights
(101 ms and 99 ms). The own cost of `spin` decreases from 94 ms to 93 ms,
yet its share increases by 0.87 percentage points. Sorting by share
highlights changes in the composition of the selection; sorting by weight
highlights changes in measured cost. This compares phases of the same
recording, not two builds, and does not establish an elapsed-time speedup.
See [comparison options](cli.md#comparing-two-recordings).

## Inspect observed presentation feedback

The toolkit’s multi-window presentation fixture exercises a distinct diagnostic:

```sh
PRESENTATION=crates/cli/tests/fixtures/multi-presentation.json
$EVP presentation "$PRESENTATION"
$EVP presentation "$PRESENTATION" --json
```

Window 1 has no observed overlap; Window 2 has one receiving draw with two milliseconds of overlap from an earlier other-window work interval on the same UI thread. This describes the observed work envelope, not exclusive CPU time or causality. A missing or incomplete observation is unknown, not zero. See [the presentation output contract](json.md) for the exact rules.

For an interactive single-window example, open `crates/cli/tests/fixtures/presentation.json` in the [optional native viewer](../viewer/README.md), rather than the multi-window fixture. The Observed draws lane uses its own nanosecond ruler, distinct from the aggregate flame’s weight axis. Select the matching UI-thread interval track, then Shift-drag across the lane to preview a time range. Release to query its aggregate flame. Compare the selected result with the CLI using the exact range shown in the viewer; neither represents exclusive frame CPU time. Switch to [Chronology](../viewer/README.md#chronological-spans) for the same trace’s recorded nested spans on a time axis; the passive observed-draw strip shares its time ruler, while aggregate selection remains separate.

## Capture your own program

Run a representative release build with debug line information. On macOS install Xcode and ensure `xctrace` is available; on Linux install `perf` and use an account authorized by the system to sample the target. The recording directory must not already exist.

```sh
$EVP record before -- ./target/release/my-app input.txt
$EVP top before
# Build the candidate with the same settings and use a new recording directory.
$EVP record after -- ./target/release/my-app input.txt
$EVP diff before after
$EVP report before after > comparison.md
```

On macOS, build a dSYM before recording a program whose code is in several libraries or crates:

```sh
dsymutil ./target/release/my-app
```

Instruments finds it beside the program. Without one it can name functions but not their source lines, and `top --by line` then reports the cost as `(unknown)`. For EV Profiler itself, a dSYM lowered the unknown share from all of the own cost to 4%, and also recovered inlined calls.

Replace `my-app` and its argument with your program. Keep workload, recorder settings and measurement unit consistent. A sampling profile is not itself a latency benchmark; pair it with repeated wall-clock measurements and correctness checks.

The [command reference](cli.md#recording-a-program) explains recording prerequisites, time limits, process attachment and errors. The [format reference](formats.md) shows what other recorders can import.
