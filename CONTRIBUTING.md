# Contributing to EV Profiler

Use rustup and the repository's pinned toolchain. Keep the lockfile stable unless updating dependencies intentionally.

```sh
make check
make scale
```

`check` runs format, strict Clippy, Rustdoc and workspace tests. `scale` runs the release-mode import scale tests; see [scale methodology](docs/scale.md) for the workload and gates.

## Verify a change

- Write a test that demonstrates the old failure. Use a small deterministic fixture for semantics and real recorder output for format behavior. Document [fixture provenance](docs/fixtures.md) and check decompressed data for private process names, paths and credentials before committing it.
- Keep import, model, analysis and output responsibilities separate. Text, JSON and Markdown should describe the same selection; use the existing golden tests to catch unintended output changes.
- Verify selection, unit, ordering, overflow and resource limits, especially for adversarial or truncated input. Avoid unnecessary copies, unbounded scratch space and expensive work for results that will not be returned.
- For a performance change, run matched release builds with representative sparse and dense workloads. Report both timing distributions and memory or instruction counts when appropriate. Verify identical answers for equivalent input; identify intentional schema changes explicitly. Use EV Profiler itself to explain the hot path, not merely to produce a headline speedup.

## Document behavior

The README is the entry point; tutorials explain a real task; reference pages define semantics, inputs and outputs. Keep exact option and data contracts alongside their implementation and tests. Every new command in a tutorial should run against a public-safe fixture or clearly identify placeholders. Update the relevant reference and examples together with code.
