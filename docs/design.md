# Design principles

EV Profiler is built for developers investigating how a program spent its resources. It accepts recordings made by other tools. It should be equally useful to a person in a terminal or to an assistant reading structured results.

## What an answer must mean

1. **Preserve what the recorder measured.** Sample weights are observations, not measured execution intervals. Missing data is not zero time; coverage and notes describe gaps.
2. **Define the denominator.** The selected tracks, time windows and stack filters determine which measurements a cost describes. The same selection must produce the same answer in text, JSON and Markdown.
3. **Keep exact arithmetic.** Timestamps, weights and reported counts are integers. Use the specified rounding when displaying percentages, rather than converting large absolute timestamps to floating point.
4. **Bound work and storage.** Readers reject invalid or excessive records with contextual errors. Avoid building results that a limit will discard and avoid waiting on large computations on an interactive frame path.
5. **Separate measurement from interpretation.** A CPU stack profile, wall duration, allocation count and display presentation each describe different phenomena. Compare like with like.

The [model](model.md) defines these rules precisely. The [architecture](architecture.md) explains where they live.

## Scope

The tool imports existing profiles and driveable system CPU recorders. Sampling and symbolication are delegated to those recorders. The default build has no independent kernel sampler. The optional [eBPF recorder](../tools/ebpf/README.md) for Linux has a workspace of its own and writes a Firefox profile, which is read like any other. There is no remote profiling service or general recording editor. The headless query and chart libraries support future interface work; a native viewer and physical 120 Hz presentation are not promises made by a passing headless scale test.

Use the [contributing workflow](../CONTRIBUTING.md) and [scale tests](scale.md) for new work. The project's own benchmark artifacts should have enough context to reproduce them: revision, machine, workload, build configuration, selection, and what was actually measured.
