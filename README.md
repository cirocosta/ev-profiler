# Explicit additional instrument: owned CPU-only probe

Build EV Profiler from the exact reviewed PR tree with Cargo release mode. Copy its binary to this directory as `head-cli` and run `rustc -O -g owned-cpu.rs -o owned-cpu`, then `python3 owned-capture.py` from a new disposable directory (the capture output must not already exist).

The probe launches its own bounded child, verifies the actual PID before attaching Time Profiler for 1200 ms using the Blank template, validates that the imported tracks belong to that child and include the known burn function, and terminates only its own child. No systemwide or GPU instruments. The native capture/portable export remain local. The script uses assertions and writes a local log and query output; avoid reusing its output directory.
