# Fixture provenance

The [import fixtures](../crates/import/tests/fixtures/) come from the small
programs beside them. EV Profiler distributes those programs, their recorded
measurements, the checking scripts and the expected results under the
[MIT License](../LICENSE). The recordings include runtime and system symbols
needed to interpret the stacks. They contain no copies of the executables.

Each linked README gives the capture commands. A new recording will have
different timings. To verify an importer, compare its results with an
independent reading of the **same recording**.

| Recording | Source and recorder | Changes to the export | Independent check |
| --- | --- | --- | --- |
| [Go profiles](../crates/import/tests/fixtures/pprof/README.md) | `workload/main.go`, Go 1.27.4 runtime/pprof on macOS arm64 | Built with `-trimpath`, executable mapped to `/work/workload` | Eight `go tool pprof -top` reports for CPU, allocations, mutex and blocking |
| [Time Profiler and signposts](../crates/import/tests/fixtures/instruments/README.md) | `workload.c` and `frames.c`, xctrace 27.3 on macOS 27.2 | Local paths under `/work/`, XML compressed, frame tables concatenated | `own.py` counts leaf weights. `during.py` checks slow paints. `spans.py` converts the same run's `frames.log` to a second timeline. |
| [Chrome trace](../crates/import/tests/fixtures/chrome/README.md) | `workload.js`, Node 24.23.0 on macOS arm64 | Unmodified, including Node version and thread metadata | `own.py` computes exclusive time from nested events |
| [V8 CPU profile](../crates/import/tests/fixtures/cpuprofile/README.md) | `workload.js`, Node 24. The exact version and platform are unknown. | Script URL under `file:///work/` | `own.py` counts 749 samples by leaf |
| [Linux perf](../crates/import/tests/fixtures/perf/README.md) | `workload.rs`, perf 6.8.12 on Ubuntu 24.04 x86-64 | Normalized path and process/thread IDs, trimmed trailing spaces, compressed | First frames in the text export give 16 layout and 8 paint samples |
| [bpftrace maps](../crates/import/tests/fixtures/bpftrace/README.md) | `workload.c` and `record.bt`, bpftrace 0.25.0 on Ubuntu 26.04 arm64 | Unmodified | The program does a known number of things and times its own sleeps. `own.py` adds up the text by leaf. |
| [macOS sample](../crates/import/tests/fixtures/sample/README.md) | `workload.c`, system `sample` on macOS 27.2.1 arm64, report version 7 | Fixed dates and executable path, removed parent shell and unused images | The report's own top-of-stack counts sum to 1,706 |

The five rows in [address-origin.xml](../crates/import/tests/fixtures/instruments/address-origin.xml)
are a synthetic test of address and symbol resolution. They have no recorder
or host metadata.

## Presentation traces

The [CLI fixtures](../crates/cli/tests/fixtures/) are EV UI writer output
from scripted frame times. The maintainer authorized redistribution of
these test outputs and the reference text under EV Profiler's MIT license.
The host platform was not recorded. The tests use the writer output directly.

- `presentation.json` comes from the 13-draw test at EV UI revision
  `c6fc09e96bc276b4bbf115c587ab77d3c4bb0b6b`. Its expected text comes from
  the former EV UI profiler.
- `multi-presentation.json` and `multi-presentation-immediate.json` come
  from the EV UI #73 writer candidate based on `275f1feb`. The
  [CLI tests](../crates/cli/tests/cli.rs) record the generator test names,
  environment variables, SHA-256 digests and expected per-window results.

## Verify the recordings

Run these commands from the repository root. The first compares the
recordings with the checked-in counts. The second checks presentation
output against the scripted cases.

```sh
cargo test --locked -p evp-import --test it -- pprof_fixtures:: real_chrome:: real_recordings:: sample_fixtures:: bpftrace::
cargo test --locked -p evp-cli --test cli -- toolkit_presentation ev_ui_writer
```
