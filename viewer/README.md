# Optional native profile viewer

A native frontend over the same profiler used by the CLI. The root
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

## Aggregate flame (default)

It begins on the CLI's default track. Previous/Next select another track,
click a bar to zoom to its weight range and see its weight, unit and name,
scroll vertically to change stack depth, scroll horizontally to pan a zoomed
weight range, and Fit resets the view. Flame widths represent accumulated
weight, not chronological duration. Panning only changes the visible range;
it reuses the existing scene without rebuilding its costs or layout. Labels
and quads are emitted only for visible, pixel-wide bars. Scene analysis runs
on the standalone latest-only worker; a host wake delivers the result rather
than continuously polling.

The aggregate flame uses physical stack paths. The same logical symbol name
can therefore label different bars. Click a bar to see its recorded source
coordinate, with **observed**, **symbol metadata**, or **source unknown**
distinguishing the evidence. A positive **recorded inline** label means the
recorder supplied an inline marker; its absence is unknown, not a confirmed
machine call. Long source paths are shortened from the left, and narrow
windows may further truncate the captions. For complete recorded labels, use
`ev-profiler stacks FILE --json --limit 0 --depth N`, with `N` at least as large
as the stack depth you need. Add `--track TRACK_NUMBER` if you selected a
non-default track in the viewer. `top --by observed-line` does not report
symbol metadata coordinates. These labels do not verify build or source identity;
no source files are opened by the viewer.

## Chronological spans

Open the shipped explicit-span trace instead of `viewer/example.folded`:

    cargo run --locked --manifest-path viewer/Cargo.toml --release -- crates/cli/tests/fixtures/presentation.json

On Linux, add `--features linux-preview` before `--` as in the example above.
Choose the UI-thread track, then select **Chronology**. This view uses the
recording's normalized nanosecond clock and the actual open intervals, not
summed or inferred stack weights. The rows are recorded nesting depths.
**Zoom +** and **Zoom -** change the time range around its center; horizontal
scroll pans it,
vertical scroll moves through depths, and Fit resets the camera. Click a
unique occurrence for its one-based span number on that track, depth, start, end, duration,
and name. A span continuing into the left edge remains visible. Returning to
**Aggregate** restores the previous aggregate track and scope; track selection
and camera changes in Chronology do not recompute the aggregate flame.

Each displayed cell describes the span(s) it overlaps:

- Color: a single identified occurrence.
- Gray: multiple occurrences. Zoom to distinguish them; clicking a mixed cell
  never selects one by guesswork.
- Thin color or gray: some time in that cell is uncovered. Its thickness is
  a marker, not a measurement of the uncovered fraction.
- Blank: no recorded span in that cell.

The header reports the effective number of columns, including when the view
is downsampled. A coarsened multi-occurrence cell does not imply a continuous
span. The chart supports only time-unit interval tracks containing explicit
spans. Sampled points, aggregate weights (including folded stacks) and direct
exclusive intervals without recorded ancestor spans cannot establish a true
chronological stack. The viewer reports these as unavailable rather than
inventing a timeline.

The bundled example is a synthetic trace. Its recorded spans illustrate
Chronology; they do not establish physical presentation or frame-rate evidence.

When the same recording has a valid legacy dispatch table, a passive
**Observed draws** strip uses the chronology's exact time range and ruler.
The source PID/TID label distinguishes a matching source thread from another
recorded thread or unknown provenance. This is time context only, not evidence
that a draw caused or exclusively owns any span. The strip shows the existing
presentation verdict colors; mixed pixels retain their stripe. Marker
positions are rounded to draw columns, and the span view may use coarser
cells; a shared time range is not exact pixel or occurrence correspondence. A short view
may hide the strip to preserve stack space. Zoom and pan move both together;
clicking the passive strip does not select a draw or modify the aggregate scope.

## Observed draws (aggregate mode)

For a legacy single-window toolkit trace with complete dispatch arguments,
the optional **Observed draws** lane uses an independent nanosecond ruler.
Its colors are the CLI's presentation verdicts; a mixed pixel retains every
class and the number of colliding rows. Click a marker (or use Left/Right
while the lane is focused) to inspect the concrete draw, including target,
dispatch, render end and receipt, including signed host-clock target deltas.
When a unique explicit frame and direct render span match the selected
draw's source thread and work interval, measured direct build/layout/hash/
paint/render durations are shown (unknown if omitted or ambiguous).
**Inspect draw N in Chronology** focuses that exact recorded frame occurrence
on the independent time camera. This is a recorded temporal match, not a
serial-to-frame association, causal attribution, or physical-presentation
proof. The focus survives geometry-only refinement but cannot select a stale
worker result; changing time, depth, track or mode clears it. Missing or
ambiguous evidence leaves the timing facts available without a frame jump.
Zoom and Fit time affect the lane only.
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

Interactive draw selection and brushing remain aggregate-mode operations.
Multi-window presentation, multiple-track timelines, a general chronological
brush, call-tree/function tables, and screenshot/report exports are outside
the current viewer. Use the headless CLI for the queries and
reports it supports.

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

The smoke exercises the default aggregate view using actual XTest clicks and
screen readback: it asserts the expected shared-model count, changed chart
pixels after zoom and horizontal
wheel panning, restoration after reversing that pan, then Fit. Never run it
on a user's ordinary display. This is software OpenGL correctness evidence,
not physical display timing or FPS.

The paint-only bounded label cache was extracted from EV UI's former
inspector; the importer, model, query engine, scene worker, and flame
layout come from this repository, not a copied profiler.
