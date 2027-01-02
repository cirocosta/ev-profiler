# EV Profiler

EV Profiler is a Rust command-line tool for recording, querying and comparing
performance profiles on macOS and Linux. Use the same commands to explore
CPU samples, allocations, lock contention and timed intervals across
[recording formats](docs/formats.md).

## Quick start

With Rust installed, run these commands from the repository root. The
included Instruments recording works on both macOS and Linux without Xcode.

```sh
cargo build --locked --release
export PATH="$PWD/target/release:$PATH"

trace=crates/import/tests/fixtures/instruments/frames.xml.gz
ev-profiler "$trace"
```

Passing a recording without a command runs `summary`. It lists the available
tracks and ranks the hottest functions. This recording has two tracks, one
for CPU samples and another for the intervals the program marked with
signposts.

## Find slow frames

Suppose scrolling stutters even though building and painting a frame takes
only 3.25 ms on average. At 120 frames per second, you have about 8.33 ms
per frame. Which frames take longer, and what runs during them?

Start with the timings and call tree for the whole recording.

```sh
ev-profiler spans "$trace"
ev-profiler tree "$trace"
```

The 120 frames range from 2.50 to 10.01 ms. Use `--during frame` to select
the intervals marked `frame` and `--longer 8.33ms` to keep only those lasting
at least 8.33 ms.

```sh
ev-profiler spans "$trace" --during frame --longer 8.33ms
ev-profiler tree "$trace" --during frame --longer 8.33ms
```

Twelve frames qualify, starting at frame 10 and recurring every tenth frame.
Compare the `total%` column in the two call trees to see how each function's
share of sampled CPU time changes.

| Function | Whole recording | 12 slow frames |
| --- | ---: | ---: |
| `paint_fast` | 41.62% | 0% |
| `build` | 30.46% | 10% |
| `paint_slow` | 27.41% | 90% |

Of these three functions, `paint_fast` accounts for the most CPU time
overall. It never appears in the slow frames.
Every tenth frame, the [simulated drawing loop](crates/import/tests/fixtures/instruments/frames.c#L41)
calls `paint_slow` instead. Painting alone takes 9 ms on that path.
Confirming a missed refresh requires display presentation timing.

## Record a running application

On macOS, `record` uses Xcode's `xctrace` with the Time Profiler template.
On Linux it uses `perf` and requires permission to sample the target.

Replace `12345` with the application's process ID. The directory `scroll`
must not exist. Reproduce the stutter during the ten-second recording.

```sh
ev-profiler record scroll --time-limit 10s --attach 12345
ev-profiler tree scroll
```

For an Instruments recording with frame signposts, list the interval
names and substitute the appropriate name for `frame`.

```sh
ev-profiler spans scroll
ev-profiler tree scroll --during frame --longer 8.33ms
```

## Command reference

Run `ev-profiler` followed by a command from the table below. For `FILE`,
use a saved profile, a directory created by `record`, or `-` for standard input. EV Profiler
detects the format and decompresses gzip input automatically. Opening a raw
Instruments `.trace` bundle requires macOS and Xcode.

| Command | Description |
| --- | --- |
| `summary FILE` | List tracks, the current selection and the hottest functions. |
| `top FILE` | Rank functions by cost. |
| `tree FILE` | Print the call tree, heaviest paths first. |
| `callers FILE` | Trace hot functions back to their callers. |
| `stacks FILE` | List the most expensive call stacks. |
| `spans FILE` | List named intervals or, with `--during`, individual occurrences. |
| `marks FILE` | List retained instant marks, in clock order across tracks. |
| `presentation FILE` | Show dispatch and display feedback from EV UI recordings. |
| `diff BEFORE AFTER` | Compare weights or shares between two recordings. |
| `report FILE [AFTER]` | Write a Markdown report for one recording or a comparison. |
| `folded FILE` | Write the selected stacks in folded format. |
| `record DIR -- PROGRAM [ARG...]` | Launch a program and record it in a new directory. |
| `record DIR --attach PID` | Record a running process in a new directory. |
| `formats` | List supported input formats. |
| `help` | Print usage and options. |

### Common options

| Option | Effect |
| --- | --- |
| `--track LIST` | Select tracks by number, separated by commas. |
| `--range START..END` | Limit the query to a time range such as `250ms..1s`. |
| `--during NAME` | Select intervals with the exact name given. |
| `--longer TIME` | Keep intervals lasting at least this long. Requires `--during`. |
| `--json` | Write query results as JSON. |

See the [full command reference](docs/cli.md) for syntax, examples and
the options each command accepts.

### Exit codes

| Status | Meaning |
| --- | --- |
| 0 | The query or recording succeeded. |
| 1 | The recording could not be read or created, or the selection failed. |
| 2 | Invalid command line. |

## Learn more

- [Getting started](docs/getting-started.md) and the [native viewer](viewer/README.md)
- [Recording formats](docs/formats.md), [profile model](docs/model.md) and [JSON output](docs/json.md)
- [Profile Go applications and compare snapshots](docs/go.md)
- [Trusting source, inline and build attribution](docs/provenance.md)
- [Query Go regions, syscalls and wake-to-run delays](tools/go-trace/README.md)
- [Record wall time on Linux, and what each wait was for](tools/ebpf/README.md)
- [Architecture](docs/architecture.md), [design](docs/design.md) and [performance measurements](docs/scale.md)
- [Contributing](CONTRIBUTING.md)

## License

EV Profiler and its native viewer are available under the [MIT License](LICENSE).
