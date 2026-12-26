# Scratch reproduction (not production code)

This branch contains the synthetic 100,000-draw trace and identical timing runner used for the projection comparison in PR #45. The synthetic JSON uncompressed SHA256 is 57c3a7bcc8ad98746e4073689daf314ff368a7fefcd2661fb70b4ad08dcd8de1. Do not treat the timing runner as a physical display benchmark.

Place a separate checkout of ev-profiler at 75b83727513614e506dce710d2bcf053338889d5 in an `ev-profiler` sibling directory next to this proof checkout (or adjust the relative paths in probe/Cargo.toml). The manifest uses that same model/chart/query/import code for both variants; the copied projection and small overlay variants differ. Use distinct target directories or force local compilation and verify separate executable hashes:

```sh
cd probe
gzip -dc dense-100k.json.gz > dense-100k.json
for spec in base head; do
  cp "$spec-presentation.rs" src/presentation.rs
  cp "$spec-variant.rs" src/variant.rs
  CARGO_TARGET_DIR="target-$spec" cargo build --locked --release
  cp "target-$spec/release/dot-projection68" "$spec-probe"
done
shasum -a 256 base-probe head-probe dense-100k.json
# use the standalone ev-profiler command and ABBA loop from the PR body
```

The native-probe script and paint_probe module are the scratch native input/paint instrumentation components; only use them on a dedicated, newly launched private Xvfb display, NEVER on the user's ordinary display. The shipped viewer does not contain this instrumentation. See the PR for the exact native and CPU diagnostic boundaries.
