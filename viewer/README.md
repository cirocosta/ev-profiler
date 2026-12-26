# Optional native profile viewer

A first native frontend over the same profiler used by the CLI. The root
workspace still builds and tests independently, without EV UI or platform
windowing dependencies. This nested workspace has its own lockfile and pins
EV UI to a tested Git revision.

![Native flame viewer showing the bundled four-stack fixture](example.png)

Screenshot captured after zooming and panning the bundled synthetic fixture in a private X11 window.

## Run

From the standalone profiler repository, on macOS:

    cargo run --locked --manifest-path viewer/Cargo.toml --release -- viewer/example.folded

On Linux with SDL2, X11/XWayland and OpenGL 4.3:

    cargo run --locked --manifest-path viewer/Cargo.toml --release --features linux-preview -- viewer/example.folded

On Linux, SIGINT and SIGTERM with default signal dispositions request an
ordinary window close, including while the window is idle. Inherited non-default
dispositions are preserved. Setting `SDL_NO_SIGNAL_HANDLERS` (even to `0`)
opts out of the viewer-owned notification bridge and uses the toolkit’s normal
SDL policy.

The optional viewer opens a file supported by evp-import. For an Instruments
bundle or a native recorder directory, give it the exported samples file.
It begins on the CLI's default track. Previous/Next select another track,
click a bar to zoom to its weight range and see its weight, unit and name,
scroll vertically to change stack depth, scroll horizontally to pan a zoomed
weight range, and Fit resets the view. Flame widths represent accumulated
weight, not chronological duration. Panning only changes the visible range;
it reuses the existing scene without rebuilding its costs or layout. Labels
and quads are emitted only for visible, pixel-wide bars. Scene analysis runs on the standalone latest-only
worker; a host wake delivers the result rather than continuously polling.

This is a deliberately small first slice, not full legacy Explorer parity.
It does not yet have the time-order stack chart, the call-tree/function
tables, a general chronological stack or span brush, multi-track selection, or screenshot/report
exports; use the headless CLI for equivalent query/report functionality
where available.

For a legacy single-window toolkit trace with complete dispatch arguments,
the optional **Observed draws** lane uses an independent nanosecond ruler.
Its colors are the CLI's presentation verdicts; a mixed pixel retains every
class and the number of colliding rows. Click a marker (or use Left/Right
while the lane is focused) to inspect the concrete draw, including target,
dispatch, render end and receipt. Zoom and Fit time affect the lane only.
Select a time-unit interval track with the trace’s explicit, nonzero PID
and TID. A valid dispatch-to-render-end interval within the recording then
filters the aggregate flame through the existing range query. Point and
aggregate tracks cannot supply this range. It is not exclusive
frame CPU cost; overlapping draws may appear in the selection. Shift-drag on
the observed-draw lane to preview a time range, then release to query the
aggregate flame for that exact half-open range. Motion does not submit a query.
Escape, leaving the lane, or a stale window geometry cancels the preview.
Clear draw restores the whole track. Missing source/timing keeps the feedback visible
without guessing a range. The lane shows observed draws, not a reconstructed
refresh grid; it does not infer GPU presentation, synthesize due wake cells,
or support the separate multi-window capture yet. Use the toolkit's
controlled recording example and CLI `presentation` for its complete
summary. This viewer does not replay the old
inspector's private self-benchmark JSONL or implement live self-recording.

## Verify

The root CLI remains unchanged:

    cargo build --locked
    target/debug/ev-profiler summary viewer/example.folded

Viewer tests:

    cargo test --locked --manifest-path viewer/Cargo.toml --features linux-preview

On macOS, omit the feature. For private Linux X11 smoke verification, install
Xvfb, XTest, SDL2, software GL, and Python Pillow. The script assumes the
bundled fonts, a 1280x900 private display at scale 1, and the debug viewer:

    cargo build --locked --manifest-path viewer/Cargo.toml --features linux-preview
    EVP_VIEWER_PRIVATE_X11=1 SDL_VIDEODRIVER=x11 LIBGL_ALWAYS_SOFTWARE=1 \
      xvfb-run -a -s '-noreset -screen 0 1280x900x24' \
      python3 viewer/tests/smoke_x11.py /tmp/ev-profiler-viewer-smoke

The smoke uses actual XTest clicks and screen readback: it asserts the
expected shared-model count, changed chart pixels after zoom and horizontal
wheel panning, restoration after reversing that pan, then Fit. Never run it
on a user's ordinary display. This is software OpenGL correctness evidence,
not physical display timing or FPS.

The paint-only bounded label cache was extracted from EV UI's former
inspector; the importer, model, query engine, scene worker, and flame
layout come from this repository, not a copied profiler.
