# Trusting a profile's attribution

When optimizing your own compiled Go, Rust or Swift program, first separate
what was measured from what the recorder says about the code. A hot function
name is a good starting point, not a unique machine-code identity.

A useful lesson from Ghidra's [source map model][ghidra] is that a source
location is separate from a symbol's name. EV Profiler uses that distinction
for profiling: when querying saved exports, it reads recorded measurements and
metadata, not executables. It does not reconstruct missing instructions, debug information or source maps.

```mermaid
flowchart LR
    A["Recorded measurement"] --> B["Weight and selection"]
    A --> C["Logical function label"]
    A --> D["Physical stack site"]
    D --> E["Sampled line or symbol fallback"]
    D --> F["Recorded inline evidence"]
    A --> G["Recorded image catalog"]
    C --> H["Functions and comparisons"]
    D --> I["Physical stack listings"]
    G --> J["Advisory build identity"]
```

| Evidence | Question it answers | Do not infer |
| --- | --- | --- |
| Selected weight | How much of this measurement belongs to a stack? | Elapsed time when the measurement is statistical CPU weight, or calls when it is sample count. |
| Logical function and name origin | How did the recorder identify this function? | A friendly name identifies exactly one physical function or build. |
| Observed source line | Where did the recorder place this frame? | Every frame represents a sampled instruction; callers can represent call sites. |
| Symbol line | What location did the symbol metadata supply? | That line was observed executing. |
| Recorded inline | Does the recording positively identify an inline expansion? | An unmarked frame is a non-inlined machine call. |
| Image catalog | Which build identifiers did the recording report? | The identifier was verified against a file on disk or that every selected frame maps to that image. |

## Inspect the evidence before optimizing

The following examples use checked-in [fixtures](fixtures.md). Run them from the
repository root with the built CLI on your `PATH`; no live capture, profiler
permissions or platform-specific tools are needed to query these saved exports.

```sh
go_profile=crates/import/tests/fixtures/pprof/cpu.pprof
rust_profile=crates/import/tests/fixtures/perf/workload.perf.gz
mac_profile=crates/import/tests/fixtures/sample/workload.sample.txt

ev-profiler top "$rust_profile" --by origin --limit 0
ev-profiler top "$go_profile" --by line --limit 3
ev-profiler top "$go_profile" --by inline --limit 0
ev-profiler stacks "$go_profile" --limit 5
ev-profiler top "$mac_profile" --by line --limit 2
```

Some results to expect from these exact fixtures:

* **Name origin:** the Rust perf export has 24 named own observations. It
  also has an absolute-address frame on all 24 stacks, despite zero
  absolute own weight. Own cost belongs to the leaf; inclusive costs
  describe stacks visiting a frame and can overlap.
* **Source-line coverage:** the Go CPU track has 1.75 s of observed own
  weight, zero symbol-fallback and zero unknown own weight. The macOS
  sample fixture's selected thread has 850 observed, zero symbol-fallback
  and three unknown own observations. A row limit changes the displayed
  rows, not these evidence totals.
* **Inline coverage:** on the same Go CPU track, 60 ms of own weight is
  recorded inline and 1.69 s is unknown. Stacks containing recorded inline
  frames weigh 700 ms. Do not add inclusive categories together: a stack
  can contain both. In the stack listing, `crypto/sha256.New` carries the
  `(recorded inline)` annotation.

The macOS sample fixture is a C program, not a Swift benchmark; it exercises
the same saved report format. These examples illustrate attribution, not
performance comparisons across the three captures.

Use `--json` for base-unit quantities and structured evidence. In physical
stack frame objects, `source_line_origin` distinguishes `observed` and
`symbol` when a line is known; `recorded_inline: true` is positive evidence.
Missing fields mean unknown. `top`, `tree` and `callers` ordinarily aggregate
logical identity rather than split functions by sampled site.

### Locate missing source evidence by module

The global source-line coverage describes the full selection. To find which
module's own weight lacks observed source sites, aggregate the leaf of every
physical stack. `--focus` is not an exact leaf-module filter: it matches
function names anywhere in the stack. Use all rows and depth one (the leaf),
then verify that the partition sums to the selected weight. Python integers
preserve the exact base-unit weights.

```sh
ev-profiler stacks "$mac_profile" --limit 0 --depth 1 --json > stacks.json
python3 - <<'PYCODE'
import collections, json
with open('stacks.json') as f:
    result = json.load(f)
modules = collections.defaultdict(lambda: dict(observed=0, symbol=0, unknown=0))
for row in result['stacks']['rows']:
    leaf = row['frames'][0] if row['frames'] else {}
    module = leaf.get('module') or None
    origin = leaf.get('source_line_origin', 'unknown')
    modules[module][origin] += row['own']
assert sum(sum(v.values()) for v in modules.values()) == result['selection']['weight']
for module, weights in sorted(modules.items(), key=lambda x: -sum(x[1].values())):
    print(repr(module), weights)
PYCODE
```

For the saved macOS `sample` fixture above, this reports:

```text
'workload' {'observed': 850, 'symbol': 0, 'unknown': 0}
'libsystem_kernel.dylib' {'observed': 0, 'symbol': 0, 'unknown': 3}
```

`None` is a missing module label, distinct from a recorded name.
This partitions **own** observations, not inclusive stack visits or function
calls. A module can contain both observed and unknown leaves. Module names
are recorded labels, not verified image identities. Use the missing-source
weight as a guide to attribution quality, not as evidence of a performance
change. Review the saved JSON for private names before sharing it.

## Comparing builds

For a performance change, capture the same workload, with the same warmup,
sampling conditions, track meaning and selection on both sides. Keep the
build and its debugging information together. The producer's metadata and the
comparison's matching policy are separate facts.

```sh
ev-profiler diff before.pprof after.pprof --sort weight
ev-profiler diff before.pprof after.pprof --by file --sort weight
ev-profiler diff before.pprof after.pprof --by origin --sort weight
```

The ordinary function comparison intentionally uses the name, module and
name origin, not definition location, so a function can move in its source
file without becoming a new name. This also means that two already-distinct
model symbols may merge into one comparison key. A stable sum can conceal
redistribution.

For a small synthetic example, use Bash and the `sample` report format:

```bash
sample_graph() {
    printf 'Call graph:\n  100 Thread_1\n    %s work (in demo) + 1 one.rs:3\n    %s work (in demo) + 1 two.rs:3\n' "$1" "$2"
}
ev-profiler diff <(sample_graph 80 20) <(sample_graph 20 80) --format sample --sort weight
ev-profiler diff <(sample_graph 80 20) <(sample_graph 20 80) --format sample --sort weight --by file
```

The first comparison has zero changed keys, with this warning:

```text
Named comparison keys combining distinct model symbols: 1 before, 1 after.
```

The second shows the redistribution: `one.rs` loses 60 observations,
`two.rs` gains 60, with the same total. File grouping is useful when the
files distinguish the symbols; it is not a new identity proof. The warning
cannot recover information the recorder or importer already collapsed.

### When one recorded thread ID has several headings

A saved native macOS sample of an owned Rust workload contained these two
call graph sections. Both headings recorded the same numeric thread ID.

| Graph heading | Retained sample rows | Observations |
| --- | ---: | ---: |
| Main Thread | 4 | 53 |
| DispatchQueue_1: com.apple.main-thread (serial) | 2 | 1,488 |

EV Profiler keeps the headings separate. The default summary selected
track 1, with 53 observations, because it had four retained sample rows rather
than two (which happened to be distinct stacks in this capture). Its hottest frame was dyld startup; the higher-weight workload section
was track 2. The default selection was not the total observation count.

On such a report, inspect the track list first, then select the relevant
heading or both headings deliberately:

```sh
ev-profiler summary report.sample.txt
ev-profiler top report.sample.txt --track 2
ev-profiler top report.sample.txt --track 1,2
```

For the measured example, these selected 53, 1,488 and 1,541 observations
respectively. The last sum combines the recorded section weights only; it
does not establish that the sections are disjoint in time, that they
represent two unique threads, or that their sum is elapsed CPU time.
The numeric thread IDs are available in `recording.tracks[].tid` in JSON.

### When distinct recorded spellings collapse before comparison

A readable Rust name deliberately omits its compiler disambiguator. Two
recorded names may therefore become one logical symbol even if their
sampled source coordinate, module, and readable name are identical.
Neither grouping by file nor observed line can undo that earlier merge.

This small synthetic example uses two distinct recorded spellings at the
same observed coordinate. The work redistributes while its measured total
is unchanged.

```bash
same_site() {
    printf 'Call graph:\n  100 Thread_1\n    %s _ZN3foo3bar17h0123456789abcdefE (in demo) + 1 shared.rs:4\n    %s _ZN3foo3bar17hfedcba9876543210E (in demo) + 1 shared.rs:4\n' "$1" "$2"
}
ev-profiler diff <(same_site 80 20) <(same_site 20 80) --format sample --sort weight
```

The default comparison has zero changed function keys: both spellings
became `foo::bar` with the same recorded module and source coordinate.
Their raw names were distinct, but even the coalesced-key diagnostic
cannot distinguish names that have already merged during import.
Neither a mangled name nor its readable form proves build or machine
identity.

A native Mac Rust 1.100.1 experiment using two versions of an owned
function compiled from the same `shared.rs:4` reproduced this distinction.
Both captures used one executable; the native report's two recorded
spellings moved from 1,289/332 to 339/1,372 observations. The readable
`proof_shared::work` row reported only 1,621 to 1,711 observations.
Inspect the original saved `sample` report's recorded labels if this
matters to your analysis; use the same thread/measurement scope and do
not infer timing or call counts from those observations.


Inspect the optional `diff.recorded_identity_context` in JSON for comparisons
of compatible image catalogs. For example,
`ev-profiler diff "$go_profile" "$go_profile" --sort weight --json` has
47 unchanged keys, zero equal reported build identities and one unresolved
shared basename: the old fixture lacks a recorded build ID. Even comparing
a file with itself does not create missing identity evidence.

Catalog comparisons are whole-recording advisories, not selected sample
mappings. They compare reported identifiers in the same format only; incomplete
catalogs, conflicting identifiers and missing metadata cannot be treated as
identity confirmation. A different reported build is a reason to check the
capture and matching, not proof of a change in execution.

### Keep source contents with the capture

Ghidra's [source file model][ghidra-source-file] distinguishes a path from
an optional typed source identifier. For profiling, a reported executable
build ID and a recorded filename still do not establish the contents of
the source file currently at that path. EV Profiler does not open those
paths or check their contents.

Native Go pprof supplies coordinates and mapping identifiers, not the
separate [Go build information](https://go.dev/src/runtime/debug/mod.go)
or a digest of each source file. Debug-prefix remapping can deliberately
change a recorded label: in an owned Swift 6.4.4 build, an explicit
`-debug-prefix-map` produced a synthetic source path in the matching
dSYM, while the native sample report retained only the basename.
Ghidra also models [path transforms][ghidra-path-transform] separately
from source identifiers. Keep any mapping you used as part of your
build settings rather than rewriting the recording's labels.

For an experiment with your own program, retain the source revision,
build command/settings, and the actual source snapshot (including relevant
generated files) with the binary and profile. For one explicitly chosen
file, record a digest **before building**; this works on macOS and Linux
if `shasum` is installed:

```sh
# From the known project directory, before building:
shasum -a 256 main.go > build-source.sha256
# Later, inspect the digest of the original source or your current copy:
shasum -a 256 main.go
cat build-source.sha256
```

In an owned Go 1.27.1 Linux allocation experiment, we kept the same
saved profile and executable, then inserted a comment in the original
fixture's source after the build:

```text
recorded source file (basename): main.go
at build: 04be41f9...        now: 879097cf...
profile digest: 44bc4faa...   unchanged
JSON output digest: 811b46db... unchanged
observed line 7 own allocation weight: 9,216,368 B
line 7 of build-time source: for i:=range out { out[i]=make([]byte,1024) }
line 7 of edited source:     if first {
```

The recorded coordinate and its weight did not change. Showing the newer
line would mislead someone investigating the allocation. A matching
digest verifies the bytes against the retained snapshot, not that the
compiler consumed that file; retain source/build inputs separately.
A mismatch or unavailable digest means the source contents are unverified
for this purpose. Use the original snapshot rather than guessing at a
new line. File paths embedded in a recording are labels, not instructions
to open local files.

[ghidra-source-file]: https://github.com/NationalSecurityAgency/ghidra/blob/60a7d049b119ec50433f0b29a407c30719ee1f49/Ghidra/Framework/SoftwareModeling/src/main/java/ghidra/program/database/sourcemap/SourceFile.java
[ghidra-path-transform]: https://github.com/NationalSecurityAgency/ghidra/blob/60a7d049b119ec50433f0b29a407c30719ee1f49/Ghidra/Framework/SoftwareModeling/src/main/java/ghidra/program/model/sourcemap/SourcePathTransformer.java

### Compare source sites within a known source revision

A function or file can retain the same selected own weight while the work
moves between two observed lines. When both recordings are from the same
known source revision and build, inspect the selected locations:

```sh
ev-profiler top before.pprof --by line --focus main.work --limit 0 --json
ev-profiler top after.pprof --by line --focus main.work --limit 0 --json
```

Check `source_line_evidence` in both answers. A symbol-definition fallback
is not an observed line; absence of source evidence is not zero execution.
The recorded source coordinates are not a stable identity across edits or
builds, even when the logical function name remains the same. An equal
reported image identifier is advisory rather than source verification.

When you have established matching source coordinates, compare the observed
sites directly:

```sh
ev-profiler diff before.pprof after.pprof --by observed-line --focus main.work --sort weight
```

Only observed positive lines participate under their recorded file and line;
the unobserved group remains in the selection denominator. This is an
own-cost comparison, not a verified source or executable identity.


### Inspect the callers of one observed leaf line

For one recording, first find an observed coordinate in `top --by observed-line --json`.
The exact recorded filename is the group name in JSON; it is not a file to
open. Set the recording and matching source label, then inspect all physical
stack rows, matching the innermost frame's evidence and coordinate:

```sh
profile=crates/import/tests/fixtures/pprof/cpu.pprof
recorded_file=slices/zsortordered.go
ev-profiler stacks "$profile" --limit 0 --json > stacks.json
python3 - "$recorded_file" 159 <<'PYCODE'
import json, sys
with open('stacks.json') as f:
    result = json.load(f)
matched = []
for row in result['stacks']['rows']:
    leaf = row['frames'][0] if row['frames'] else {}
    if (leaf.get('source_line_origin') == 'observed'
            and leaf.get('file') == sys.argv[1]
            and leaf.get('line') == int(sys.argv[2])):
        matched.append(row)
        print(row['own'], [frame['name'] for frame in row['frames'][1:]])
print('matching paths:', len(matched))
print('matching own:', sum(row['own'] for row in matched))
PYCODE
```

For the checked-in fixture this returns 10 paths with a total own cost of
130,000,000 ns (130 ms), out of 1,750,000,000 ns selected. To limit a
workflow to stacks containing a function-name substring, add the same
`--focus` to both the initial observed-line query and the stacks export.
Focus can match any ancestor; a coordinate need not belong to just one
logical symbol.

Python preserves exact integer weights. Stack frames are ordered innermost
first; increase `--depth` if outer callers are truncated. The predicate
excludes a symbol-definition fallback with the same file and line, as well as a stack
with that coordinate only in an ancestor. Sum the retained `own` weights
to get the matching leaf cost; the original selection's weight is still the
whole pre-predicate selection, not this narrowed denominator. Use the
recorded unit and remember that equal coordinates do not establish source
or executable identity. A row limit before this external predicate would
hide matching stacks; the unrestricted export can be large for a deeply
sampled recording.


### Sampling context

A pprof capture can declare a sampling period, type and unit. Go heap
profiles generated with different `runtime.MemProfileRate` values can have
different sampling density and uncertainty even when both report bytes.
The runtime already estimates allocation weights from its sampling rate;
do not multiply the imported weights by that rate again. A merged profile
may report a single period for captures taken with different settings.
Matching period metadata alone does not establish comparable conditions.
See [Go sampling documentation][go-rate] and the [pprof merge implementation][merge].

## Preparing your own recordings

Use optimized builds representative of the workload, and retain their matching
debug artifacts and source revision. Avoid rebuilding an artifact merely to
fill in missing metadata from a different capture.

* **Go:** prefer the existing pprof function and inline-chain information
  (see the [pprof format][pprof]). A single function name or file/line
  lookup need not preserve a whole inline chain. See the [Go profiling
  guide](go.md) for workload scopes, allocation measurements and repeatable
  snapshots.
* **Rust:** keep the matching debug information for the optimized build,
  following [rustc's debug-information options][rust]. The Linux perf fixture
  was exported with `--no-inline`; it cannot demonstrate positive inline
  evidence. A stripped build without matching debug metadata may have
  less attribution, even when the measured weight is still useful.
* **Swift:** keep the exact Xcode build and matching dSYM for your own
  macOS/iOS application. Apple's [debug-information guide][apple] explains
  why matching build UUIDs matter. EV Profiler reads the saved profiler
  export; it does not look up or validate dSYM files itself.

Review profile contents before sharing: names, paths, labels and recorded IDs
can reveal information about your code. Instruments import deliberately
keeps only source basenames; other formats can retain full source paths.

For exact field semantics and supported format limitations, see
[recording formats](formats.md), [the profile model](model.md) and
[JSON output](json.md).

[ghidra]: https://ghidra.re/ghidra_docs/api/ghidra/program/model/sourcemap/SourceMapEntry.html
[pprof]: https://github.com/google/pprof/blob/main/proto/profile.proto
[rust]: https://doc.rust-lang.org/rustc/codegen-options/#debuginfo
[apple]: https://developer.apple.com/documentation/xcode/building-your-app-to-include-debugging-information

[go-rate]: https://pkg.go.dev/runtime#MemProfileRate
[merge]: https://github.com/google/pprof/blob/main/profile/merge.go
