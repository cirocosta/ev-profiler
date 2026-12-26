# Architecture

The command-line tool, importers and chart library share a profile model. A decoder translates a recording into that model once. Selection and analysis code then answer queries without knowing the input format. Output rendering does not recalculate costs.

```mermaid
flowchart TD
    I[evp-import] --> M[evp-model]
    A[evp-analysis] --> M
    C[evp-chart] --> A
    C --> M
    Q[evp-query] --> A
    Q --> M
    CLI[evp-cli] --> Q
    CLI --> I
    CLI --> R[evp-record]
    CLI --> M
    CLI --> A
```

Arrows point from a client to a dependency. The model and recorder have no runtime crate dependencies of their own.

| Crate | Responsibility |
| --- | --- |
| [`evp-model`](../crates/model) | Immutable profile, IDs, logical functions, physical frame sites, shared call paths, tracks, spans, builder and bounds. |
| [`evp-import`](../crates/import) | Detect and decode each supported file format, decompress within limits, then construct a model. |
| [`evp-analysis`](../crates/analysis) | Select tracks/windows/stacks, accumulate own and inclusive costs, compute callers and coverage. |
| [`evp-query`](../crates/query) | Typed query results, ranking, comparison and the JSON contract. |
| [`evp-chart`](../crates/chart) | Flame layout, drawing lists, axes, and asynchronous scene preparation. |
| [`evp-record`](../crates/record) | Run the operating system's recorder/exporter as a subprocess, preserving its capture. |
| [`evp-cli`](../crates/cli) | Command parsing, selection, file handling, text/JSON/Markdown presentation, exit codes. |

## Two paths, one model

```mermaid
flowchart LR
    P[Program] --> R[System recorder]
    R --> F[Recording or export]
    F --> I[Import and validate]
    I --> M[Immutable Profile]
    M --> S[Selection]
    S --> C[Costs and coverage]
    C --> Q[Typed query results]
    C --> V[Chart scene]
    Q --> O[Text, JSON, Markdown]
```

The immutable model shares stack prefixes instead of storing every frame of every sample independently. Function identity is separate from source-site identity so a file or line query can attribute observations without splitting the identity of a logical function. See [the model](model.md) for exact semantics.

A chart scene may be too expensive to rebuild within one refresh interval on a large recording. The chart worker computes costs, layout and coverage for a selection outside the frame path. A viewport reads a ready scene and prepares drawing lists; panning or zooming it does not need to select samples again. Changing the data selection is a separate operation. The default workspace contains this headless chart machinery. The optional [native viewer](../viewer/README.md) has a separate workspace and lockfile; it consumes the same importer, query and chart libraries and uses EV UI for the window. Its default aggregate viewport follows the preceding scene path.

The viewer's chronological span mode has its own [latest-only worker](../viewer/src/chronology.rs) over the same immutable profile. The worker indexes original span occurrences by depth for one track, then projects the visible clock range into at most 16,384 cells. A new camera request does not traverse the entire recording on the UI thread or rebuild aggregate costs. The view paints only a matching completed projection; unavailable or mixed observations are not invented stack identities. When present, the passive legacy draw strip reuses the existing verdict projection with that ready scene’s exact time range, not a second camera or aggregate scope. See [scale](scale.md) for the actual aggregate test boundary; CPU projection tests do not measure physical presentation.

## Engineering boundaries

- Importers depend on the model, not the CLI or query output. Format modules share parsing/budget primitives; Chrome's embedded V8 profiles are a deliberate exception to their otherwise independent decoders.
- Serialization belongs to the query and CLI layers. Core model, analysis, chart and decoders do not derive `serde` traits. The JSON representation is a separately tested contract.
- Public model accessors define what higher-level crates can observe. Avoid leaking interior storage into format-specific or view code.
- The default workspace forbids unsafe Rust; the optional viewer has a separate native boundary for window startup and Linux signal integration. Tests exercise decoding through public entry points and check real fixtures, independent expected answers, malformed input, and output golden files. Large synthetic tests run separately in release mode.
- Add a crate when it enforces a meaningful dependency or build boundary. If the goal is solely faster compilation, measure incremental edits and linking, not only a clean build.

See [CONTRIBUTING](../CONTRIBUTING.md) for the development workflow and [design](design.md) for the measurement rules behind the product.
