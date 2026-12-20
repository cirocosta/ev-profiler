# Architecture

How the workspace is cut into crates, and why. The charter says what
the project is; the specs say what each part does. This says where
code lives, which crate may depend on which, and what the cut costs
to build.

## The crates

```mermaid
flowchart TD
    model["evp-model<br/>the recording in memory"]
    analysis["evp-analysis<br/>selections, costs, callers"]
    chart["evp-chart<br/>flame graph, axis"]
    query["evp-query<br/>the answers, as values"]
    import["evp-import<br/>every decoder, detection, gzip"]
    record["evp-record<br/>xctrace as a subprocess"]
    cli["evp-cli<br/>the ev-profiler binary"]

    analysis --> model
    chart --> analysis
    query --> analysis
    import --> model
    cli --> query
    cli --> import
    cli --> record
```

| Crate | Directory | Holds | Depends on |
| --- | --- | --- | --- |
| `evp-model` | `crates/model` | Ids, symbols, call paths, tracks, samples, spans, marks, `Profile`, `Builder`, `Limits`. | nothing |
| `evp-analysis` | `crates/analysis` | `Selection`, windows and filters, `Costs`, `Callers`, occurrences of spans. | model |
| `evp-chart` | `crates/chart` | Flame graph layout and drawing lists, the axis. What a viewer draws from. | model, analysis |
| `evp-query` | `crates/query` | `pick` and the answers of the commands as values that serialize, comparison, the JSON schema. | model, analysis, `serde` |
| `evp-import` | `crates/import` | One module for each decoder, the readers under them (JSON, XML, protobuf), detection, gzip, the size limit, `open` and `decode`. | model, `flate2`, `rustc-demangle` |
| `evp-record` | `crates/record` | The system recorders as bounded subprocesses. Decodes nothing. | nothing |
| `evp-cli` | `crates/cli` | Arguments, files, the text and Markdown forms, exit status. The binary is `ev-profiler`. | model, analysis, query, import, record, `serde`, `serde_json` |

Every package is `evp-ROLE` and its directory is the role. The binary
keeps the project's name.

Still to come, and where they attach: `evp-frames` (the frame
recording format) on the model alone, so any application can link it;
`evp-view` (the viewer's components) on model, analysis, chart and
ev-ui, and on nothing that reads a file or writes JSON.

## Rules

1. **Dependencies point up the diagram only.** The model depends on
   nothing. A decoder makes a profile and knows nothing of what is
   asked of it. What draws does not know what prints.
2. **Only `evp-query` and `evp-cli` depend on `serde`.** The model, the
   analysis, the chart and every decoder build without a procedural
   macro. The names that schema 1 gives to the model's enums are
   written in `evp-query`, with a test that pins them.
3. **A decoder does not use another decoder.** Inside `evp-import` a
   format's module uses the model and the shared modules (`json`,
   `budget`, `index`, `position`, `text`, `demangle`, `error`). The one
   exception: Chrome traces embed V8 profiles, so `chrome` uses
   `cpuprofile`. The compiler does not enforce this; review does.
4. **Nothing above the model reaches into it.** What the analysis needs
   of a call path is public (`Profile::frame`), and so is what a query
   needs of the analysis.
5. **One integration test binary for each crate**: `tests/it/main.rs`
   with a module for each subject. `scale` in `evp-import` is the
   exception, because `make scale` builds it alone, in release. The
   decoders' tests go through `decode`, so they see detection and the
   errors as a user reads them. Fixtures are in
   `crates/import/tests/fixtures`.
6. **No unsafe, anywhere.** Lints are the workspace's, inherited by
   every crate.

## Build

Measured on one machine (12 cores, other work running on it), with
`cargo build --timings` and `time`. "Before" is one core crate, one
crate of decoders, the recorder and the binary.

A clean build before, debug, 3.3 s. The workspace's own code ran last
and in a line:

| Step | Starts | Takes |
| --- | --- | --- |
| `proc-macro2`, `quote`, `syn`, `serde_derive`, `serde` | 0.1 s | until 2.0 s |
| the core (model, analysis, queries) | 2.0 s | 0.5 s |
| every decoder | 2.3 s | 0.7 s |
| the binary | 3.0 s | 0.3 s |

The core derived `Serialize` on enums of the model, so the model, and
every decoder behind it, waited two seconds for a procedural macro
that only the JSON output needs. Rule 2 removes that wait: model,
analysis, chart and import now build while `syn` does, and only the
queries and the binary come after `serde`.

Time until everything is built, before and now:

| | Before | Now |
| --- | --- | --- |
| Clean, debug | 3.3 s | 2.7 to 3.0 s |
| Clean, release | 5.1 to 5.3 s | 4.3 s |
| Tests, after an edit to the model | 1.4 to 1.7 s | 2.0 to 2.7 s |
| Tests, after an edit to the analysis | 1.5 to 1.9 s | 1.9 to 2.2 s |
| Tests, after an edit to a decoder | 1.1 to 1.3 s | 1.0 to 1.5 s |
| Tests, after an edit to the chart | 1.6 to 1.8 s | 0.8 to 1.0 s |
| Tests, after an edit to a query | 2.0 to 2.4 s | 1.2 s |

An edit low in the core got slower: three crates now sit above the
model where there was one. Everything else got faster.

### What a crate costs

A split does not only add parallelism. On this machine each crate
that is rebuilt costs about 0.2 s of system time whatever its size,
and each test executable about 0.4 s to link. For tests a crate is
compiled twice, with and without `cfg(test)`.

We tried one crate for each family of decoders (eight crates under a
facade). The same code then took 1.6 to 2.6 s to rebuild for tests
after an edit to one decoder, and 3.6 to 5.3 s after an edit to the
model, with system time more than doubled. A clean build gained
nothing: the decoders finish before `serde_derive` either way. That
split was taken back, and twenty integration test binaries became
seven.

So, before cutting a crate out:

- cut where a dependency should not cross (rule 1, rule 2), or where
  something large will sit that most edits should not rebuild (the
  viewer and ev-ui);
- do not cut to make small things build in parallel. They already
  build faster than they link;
- measure the edit loop, not only the clean build:
  `touch` a file, then `time cargo test --workspace --no-run`.

Run-time cost of the boundaries: none measured. The small accessors
that cross crates in loops are `#[inline]`, and `make scale` gives the
same numbers as before the cut (see `docs/scale.md`). There is no LTO.
