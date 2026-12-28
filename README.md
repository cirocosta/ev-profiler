# EV Profiler

EV Profiler is a Rust command-line tool for reading, querying and comparing performance recordings. It turns profiles from existing recorders into a common model so you can investigate hot functions, call stacks, allocations, lock contention and timed intervals without learning a different query interface for each format.

Analyze a saved recording on macOS or Linux. To capture a new CPU profile, the tool uses Xcode's `xctrace` on macOS or `perf` on Linux. It also produces JSON for programs and Markdown for performance reviews.

## Try it

With Rust installed, clone this repository and run these commands from its root. The checkout selects its Rust toolchain automatically.

```sh
cargo build --locked --release
./target/release/ev-profiler top crates/import/tests/fixtures/pprof/cpu.pprof --limit 5
```

This reads a real CPU recording shipped with the repository. No recorder, elevated permissions or graphical display is needed for this exercise.

## Learn more

For an optional graphical aggregate flame and chronological span explorer, see the [native viewer](viewer/README.md). The default CLI build has no graphical dependencies.

- [First investigation: from a recording to a hot function](docs/getting-started.md)
- [Command reference](docs/cli.md)
- [Supported recording formats](docs/formats.md)
- [Profile model and selection semantics](docs/model.md)
- [JSON output contract](docs/json.md)
- [Architecture](docs/architecture.md) and [design](docs/design.md)
- [Scale and performance measurement](docs/scale.md)
- [Contributing](CONTRIBUTING.md)

The project is evolving; use the source and documentation for the same revision.

## License

EV Profiler and its native viewer are available under the [MIT License](LICENSE).
