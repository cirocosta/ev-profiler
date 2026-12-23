# Named-frame prefix cache experiment, 2026-12-23

All inputs in this experiment are synthetic except the repository's
existing sanitized 24-sample perf fixture. Repeated real fixture
observations form an artificial replay, not independent samples.
No real-user traces are retained here.

Base: 98bae7d8d2166aa42b12895b0ea5b5e8a1331024.
Rejected initial implementation: 0a55ed985a7aa0b1892272e25d914bac1dc510e0.
Final tested source: 233aa265de18b50c99273fa955614c6e68150ba9.
The final candidate lazily tests address-fallback only when raw PCs
differ (the first candidate incurred that check while parsing *all*
frames). Both final host measurements used the same benchmark harness.

## Reproduce

Use two isolated release checkouts named base and candidate inside an
experiment directory. Copy bench_prefix.rs identically into
crates/import/examples/ in each, and build with
cargo build --locked --release -p evp-import --example bench_prefix.
Copy the three scripts into the experiment directory; run
python3 gen.py "$PWD", then
python3 run_bench.py "$PWD" "taskset -c 3" 15 on Linux with available CPU
3 (empty affinity argument on Mac). Each process reads/generates its
input before timing; one warm-up and 15 timed decodes, three ABBA pairs
per workload, 90 samples per variant. The measured value is elapsed
decode_as(PerfScript) CPU/wall time in process, including parser/model
construction but not disk I/O, process spawn, profile drop or output.
No physical frame time or input latency claim.

The CSVs retain every measured round. Rejected v1 Mac used nine timed
decodes per process. Rejected v1 XPS used fifteen. Final Mac and XPS
used fifteen. input-sha256.txt identifies the generated inputs.

For profile equality, run bench_prefix INPUT 0 in both worktrees and
compare the complete Debug representation byte-for-byte. Six controls
(constant, leaf, all, mixed, real, real-replay) were identical on both
hosts. CLI top/tree results also matched on the Mac.

For attribution, using a Release ev-profiler built from base on macOS:
ev-profiler record capture -- path/to/bench_prefix all.perf 250
ev-profiler top capture --limit 100
The two top tables here are actual separate Instruments captures for
the same 250 timed decodes plus warm-up each. Only synthetic scratch
paths and benchmark PID have been redacted; no raw trace bundles are
included. Sample weights are statistical, not exact elapsed timings.
XPS sampling was unavailable under existing permissions; XPS is a
timing host only.

Do not merge this evidence-only branch; it is linked from the product
PR as an immutable reproducibility artifact.
