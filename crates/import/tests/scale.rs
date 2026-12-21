//! How long large recordings take, and how much memory a profile adds. Run
//! with `make scale`: the tests are ignored otherwise, because they
//! only mean something in a release build.
//!
//! The recordings are synthetic, sized near the input limit, and shaped
//! like real ones: deep stacks that share long prefixes, a few thousand
//! functions, several threads. The budgets are in docs/scale.md.

use evp_analysis::{Costs, Selection, Sort};
use evp_chart::flame::Flame;
use evp_chart::latest::Latest;
use evp_chart::scene::{Scenes, Scope, scenes};
use evp_import::{Format, Limits, decode_as};
use evp_model::{Builder, Kind, PathId, Profile, SymbolRef, TrackId, TrackSpec, Unit};
use evp_query::RowLimit;
use evp_query::{Cut, Pick, Tracks, functions, pick, tree};
use std::fmt::Write as _;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Resident memory of this process in bytes, as the system reports it.
/// The workspace forbids unsafe code, so no allocator is wrapped.
fn resident() -> usize {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    let kib: usize = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap();
    kib * 1024
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }
}

/// Stacks as lists of function numbers, drawn from one call tree of
/// `paths` nodes, as the samples of a real program are: far more
/// samples than distinct call paths.
fn stacks(count: usize, paths: usize, functions: usize, depth: usize) -> Vec<Vec<u32>> {
    let mut random = Random(0x2545_F491_4F6C_DD1D);
    // each node: its parent, its function, its depth.
    let mut nodes: Vec<(usize, u32, usize)> = vec![(0, 0, 1)];
    while nodes.len() < paths {
        let parent = random.below(nodes.len());
        if nodes[parent].2 < depth {
            // a few hot functions and a long tail.
            let function = random.below(functions).min(random.below(functions));
            nodes.push((
                parent,
                u32::try_from(function).unwrap(),
                nodes[parent].2 + 1,
            ));
        }
    }
    (0..count)
        .map(|_| {
            let mut node = random.below(nodes.len()).max(random.below(nodes.len()));
            let mut stack = Vec::with_capacity(nodes[node].2);
            while node != 0 {
                stack.push(nodes[node].1);
                node = nodes[node].0;
            }
            stack.push(nodes[0].1);
            stack.reverse();
            stack
        })
        .collect()
}

fn name(function: u32) -> String {
    format!(
        "crate_{}::module::Type<T>::function_{function}",
        function % 97
    )
}

fn folded(stacks: &[Vec<u32>]) -> String {
    let mut text = String::new();
    for (i, stack) in stacks.iter().enumerate() {
        for (depth, &function) in stack.iter().enumerate() {
            if depth != 0 {
                text.push(';');
            }
            text.push_str(&name(function));
        }
        let _ = writeln!(text, " {}", 1 + i % 7);
    }
    text
}

fn perf(stacks: &[Vec<u32>]) -> String {
    let mut text = String::new();
    for (i, stack) in stacks.iter().enumerate() {
        let (thread, micros) = (i % 16, i * 250);
        let _ = writeln!(
            text,
            "worker {}/{} [{:03}] {}.{:06}: cycles:u:",
            4000,
            4000 + thread,
            thread % 8,
            100 + micros / 1_000_000,
            micros % 1_000_000
        );
        for &function in stack.iter().rev() {
            let _ = writeln!(
                text,
                "\t{:16x} {}+0x{:x} (/usr/lib/app/lib{}.so)",
                0x7f00_0000_0000u64 + u64::from(function) * 64,
                name(function),
                function % 251,
                function % 13
            );
        }
        text.push('\n');
    }
    text
}

struct Measured {
    profile: Profile,
    line: String,
}

/// Decode, then answer the questions an interaction asks, timing each.
fn measure(label: &str, format: Format, bytes: &[u8]) -> Measured {
    #[allow(clippy::cast_precision_loss)] // sizes far below 2^52
    let mib = |bytes: usize| bytes as f64 / (1024.0 * 1024.0);
    let before = resident();
    let started = Instant::now();
    let profile = decode_as(format, bytes, Limits::default()).unwrap();
    let decode = started.elapsed();
    let held = resident().saturating_sub(before);

    let asked = Pick {
        tracks: Tracks::All,
        ..Pick::default()
    };
    let picked = pick(&profile, &asked).unwrap();
    let started = Instant::now();
    let mut costs = Costs::of(&picked.selection);
    let first = started.elapsed();
    // what a brush does over and over: the same question, new range.
    let started = Instant::now();
    for _ in 0..10 {
        costs.rebuild(&picked.selection);
    }
    let again = started.elapsed() / 10;
    let started = Instant::now();
    let rows = functions(&profile, &costs, Sort::Total, false, RowLimit::new(100))
        .rows
        .len()
        + tree(
            &profile,
            &costs,
            Cut {
                min_weight: costs.total() / 1000,
                depth: 64,
                limit: RowLimit::new(1000),
            },
        )
        .rows
        .len();
    let answers = started.elapsed();
    let samples: usize = profile.tracks().iter().map(|t| t.samples().len()).sum();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let line = format!(
        "| {label} | {:.0} MiB | {samples} | {} | {} | {:.0} ms | {:.0} MiB/s | {:.0} MiB | {:.1} ms | {:.1} ms | {:.2} ms |",
        mib(bytes.len()),
        profile.path_count(),
        profile.symbols().len(),
        ms(decode),
        mib(bytes.len()) / decode.as_secs_f64(),
        mib(held),
        ms(first),
        ms(again),
        ms(answers),
    );
    assert!(rows > 100);
    // docs/scale.md: an order of magnitude under what was measured, so
    // that a slow machine passes and a quadratic change does not.
    #[allow(clippy::cast_precision_loss)]
    let rate = bytes.len() as f64 / (1024.0 * 1024.0) / decode.as_secs_f64();
    assert!(rate > 50.0, "{label}: decodes {rate:.0} MiB/s");
    assert!(
        held < bytes.len(),
        "{label}: the profile is larger than its text"
    );
    assert!(
        again < Duration::from_millis(100),
        "{label}: costs take {again:?}"
    );
    Measured { profile, line }
}

const SAMPLES_AT_THE_LIMITS: usize = 3_900_000;

/// A minute of frames at 120 Hz.
const FRAMES: u64 = 7200;

/// A profile as large as the limits allow, made without a decoder, and
/// how long it took to finish.
fn largest_profile() -> (Profile, Duration) {
    let limits = Limits::default();
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut builder = Builder::with_limits("limits", limits);
    let symbols: Vec<_> = (0..50_000u32)
        .map(|i| {
            builder
                .symbol(SymbolRef::new(&name(i)).module("app"))
                .unwrap()
        })
        .collect();
    let mut paths = vec![(PathId::ROOT, 0usize)];
    while paths.len() < 1_900_000 {
        let (parent, depth) = paths[random.below(paths.len())];
        if depth < 200 {
            let symbol = symbols[random.below(symbols.len()).min(random.below(symbols.len()))];
            paths.push((builder.push(parent, symbol).unwrap(), depth + 1));
        }
    }
    let tracks: Vec<_> = (0..16)
        .map(|i| {
            let name = format!("thread {i}");
            builder
                .track(TrackSpec::new(&name, Kind::Points, Unit::Time))
                .unwrap()
        })
        .collect();
    for i in 0..SAMPLES_AT_THE_LIMITS {
        let path = paths[1 + random.below(paths.len() - 1)].0;
        builder
            .point(tracks[i % 16], i as u64 * 250, 1000, path)
            .unwrap();
    }
    let started = Instant::now();
    let profile = builder.finish().unwrap();
    (profile, started.elapsed())
}

/// What the answers cost when a recording is as big as it can be.
/// The visible bars on a frame, from a layout that already exists.
/// Report CPU work separately from layout and from actual rendering.
fn draw_frame(flame: &Flame, width: u32, zoom: u64) -> (Duration, usize) {
    let span = flame.total() / zoom;
    let mut out = Vec::new();
    let mut times = Vec::new();
    let mut count = 0;
    for frame in 0..=20 {
        let start = (flame.total() - span) * frame / 20;
        let shown = start..start + span;
        let before = Instant::now();
        let mut visible = 0;
        for row in 0..flame.rows() {
            std::hint::black_box(flame.draw(row, &shown, width, &mut out));
            visible += std::hint::black_box(out.as_slice()).len();
        }
        let elapsed = before.elapsed();
        assert!(visible > 0 && visible <= width as usize * flame.rows());
        if frame != 0 {
            times.push(elapsed);
            count += visible;
        }
    }
    times.sort_unstable();
    (times[times.len() / 2], count / times.len())
}

/// The longest that `work` runs on after it is told to stop, over
/// stops at every half millisecond of its course. `work` is given the
/// question to ask and says whether it finished. A run that finishes
/// after it was told to stop ran on as well: a stage that never asks
/// is counted, not passed over.
fn stop_latency(mut work: impl FnMut(&dyn Fn() -> bool) -> bool) -> Duration {
    let mut worst = Duration::ZERO;
    let mut after = Duration::ZERO;
    loop {
        let started = Instant::now();
        let finished = work(&|| started.elapsed() >= after);
        let took = started.elapsed();
        if finished && took <= after {
            return worst;
        }
        worst = worst.max(took.saturating_sub(after));
        after += Duration::from_micros(500);
    }
}

/// A viewer gives up work that a newer question replaced: how long
/// until the thread is free again, for the costs of `whole` and for
/// the layout of them.
fn stopping(whole: &Selection<'_>, costs: &Costs, flame: &mut Flame) -> String {
    let layout = stop_latency(|stopped| flame.rebuild_unless(costs, stopped));
    let mut given_up = Costs::default();
    let rebuild = stop_latency(|stopped| given_up.rebuild_unless(whole, stopped));
    assert_eq!(given_up.total(), costs.total());
    // a frame at 120 Hz is 8.3 ms.
    assert!(
        rebuild < Duration::from_millis(4) && layout < Duration::from_millis(4),
        "work that is stopped runs on for {rebuild:?} (costs), {layout:?} (flame graph)"
    );
    format!(
        "stopped part way, at the worst of a stop every 0.5 ms: costs of everything run on \
         for {:.2} ms, the flame graph of everything for {:.2} ms",
        rebuild.as_secs_f64() * 1000.0,
        layout.as_secs_f64() * 1000.0,
    )
}

/// How long the function table and the call tree of `costs` take.
fn answers(profile: &Profile, costs: &Costs) -> Duration {
    let started = Instant::now();
    let cut = Cut {
        min_weight: costs.total() / 1000,
        depth: 64,
        limit: RowLimit::new(1000),
    };
    let rows = functions(profile, costs, Sort::Total, false, RowLimit::new(100))
        .rows
        .len()
        + tree(profile, costs, cut).rows.len();
    let answers = started.elapsed();
    assert!(rows > 100);
    answers
}

/// Take scenes until the newest scope is answered.
fn settle(latest: &mut Latest<Scenes>) {
    let started = Instant::now();
    while latest.busy() {
        if let Some(outcome) = latest.update() {
            outcome.unwrap();
        }
        assert!(started.elapsed() < Duration::from_secs(30) && !latest.lost());
        std::thread::sleep(Duration::from_micros(200));
    }
}

/// The frames of a viewer while the user drags a range across the
/// largest recording, at 120 Hz: every frame asks for the scene of
/// where the range is now, takes a scene if one is ready, and draws
/// the flame graph that it has. The costs are computed on the worker.
/// What is measured is the thread that draws.
fn dragging(profile: &Arc<Profile>, tracks: &[TrackId]) -> String {
    const FRAME: Duration = Duration::from_micros(8333);
    const FRAMES: u64 = 240;
    let before = resident();
    let tracks: Arc<[TrackId]> = tracks.into();
    let mut latest = scenes(Arc::clone(profile), Arc::new(|| {})).unwrap();
    // the picture before the drag is of everything.
    latest.replace(Scope::of(Arc::clone(&tracks)));
    settle(&mut latest);
    let tenth = profile.duration() / 10;
    let at = |frame: u64| {
        let start = (profile.duration() - tenth) * frame / FRAMES;
        Scope {
            range: Some(start..start + tenth),
            ..Scope::of(Arc::clone(&tracks))
        }
    };
    let (mut asks, mut frames, mut taken) = (Vec::new(), Vec::new(), 0);
    let mut out = Vec::new();
    let started = Instant::now();
    for frame in 0..FRAMES {
        let began = Instant::now();
        latest.ask(at(frame));
        if let Some(outcome) = latest.update() {
            outcome.unwrap();
            taken += 1;
        }
        asks.push(began.elapsed());
        let flame = &latest.current().flame;
        let shown = 0..flame.total();
        for row in 0..flame.rows() {
            std::hint::black_box(flame.draw(row, &shown, 1536, &mut out));
        }
        frames.push(began.elapsed());
        let next = FRAME * u32::try_from(frame + 1).unwrap();
        std::thread::sleep(next.saturating_sub(started.elapsed()));
    }
    // the pointer rests: where it rests is what ends up on screen.
    settle(&mut latest);
    assert_eq!(latest.current().scope, Some(at(FRAMES - 1)));
    // a change that makes the scene on its way worthless.
    latest.ask(Scope::of(Arc::clone(&tracks)));
    std::thread::sleep(Duration::from_millis(10));
    let began = Instant::now();
    latest.replace(at(0));
    settle(&mut latest);
    let replaced = began.elapsed();
    // and every one of the three scenes has held everything.
    for _ in 0..3 {
        latest.replace(Scope::of(Arc::clone(&tracks)));
        settle(&mut latest);
        latest.replace(at(0));
        settle(&mut latest);
    }
    let memory = resident().saturating_sub(before);
    asks.sort_unstable();
    frames.sort_unstable();
    let p99 = |sorted: &[Duration]| sorted[sorted.len() * 99 / 100];
    let (ask, frame, slowest) = (p99(&asks), p99(&frames), frames[frames.len() - 1]);
    // results keep coming while the range moves, the thread that draws
    // never waits for one, and a frame at 120 Hz is 8.3 ms.
    assert!(taken >= 20, "{taken} scenes in {FRAMES} frames of a drag");
    assert!(
        ask < Duration::from_micros(500),
        "asking and taking take {ask:?} of a frame"
    );
    assert!(
        frame < Duration::from_millis(4) && slowest < FRAME,
        "a frame of a drag takes {frame:?}, the slowest {slowest:?}"
    );
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    format!(
        "a drag of a tenth of the clock over {FRAMES} frames at 120 Hz, the worker computing: \
         {taken} scenes shown; a frame (ask, take, draw at 1536 px) {:.2} ms at the 99th \
         percentile and {:.2} ms at the worst, of which asking and taking {:.3} ms; a scene \
         that replaces one on its way {:.1} ms; the worker and its three scenes add {} MiB",
        ms(frame),
        ms(slowest),
        ms(ask),
        ms(replaced),
        memory >> 20,
    )
}

fn at_the_limits() -> String {
    let (profile, finish) = largest_profile();
    let profile = Arc::new(profile);
    let samples = SAMPLES_AT_THE_LIMITS;
    let all: Vec<_> = profile.track_ids().collect();
    let whole = Selection::new(&profile, &all, None).unwrap();
    let started = Instant::now();
    let mut costs = Costs::of(&whole);
    let first = started.elapsed();
    // a brush over a tenth of the recording, on every track.
    let tenth = profile.duration() / 10;
    let brush = Selection::new(&profile, &all, Some(tenth * 4..tenth * 5)).unwrap();
    let started = Instant::now();
    costs.rebuild(&brush);
    let again = started.elapsed();
    let answers = answers(&profile, &costs);
    // the flame graph of everything, from the costs of everything.
    costs.rebuild(&whole);
    let started = Instant::now();
    let mut flame = Flame::of(&costs);
    let layout = started.elapsed();
    let stopping = stopping(&whole, &costs, &mut flame);
    let dragging = dragging(&profile, &all);
    let (full_draw, full_bars) = draw_frame(&flame, 1536, 1);
    let (zoom_draw, zoom_bars) = draw_frame(&flame, 1536, 10);
    // a brush over a ten-thousandth of the recording. the least of a
    // few runs: this is short enough for the machine to disturb.
    let sliver = profile.duration() / 10_000;
    let narrow = Selection::new(&profile, &all, Some(sliver * 4000..sliver * 4001)).unwrap();
    let small = (0..5)
        .map(|_| {
            let started = Instant::now();
            costs.rebuild(&narrow);
            flame.rebuild(&costs);
            started.elapsed()
        })
        .min()
        .unwrap();
    assert!(costs.samples() > 100 && flame.rows() > 1);
    // the frames of a minute at 120 Hz, and of each a hundredth: what
    // `--during` selects when the span is a short phase of every frame.
    let period = profile.duration() / FRAMES;
    let phases: Vec<_> = (0..FRAMES)
        .map(|i| i * period + period / 2..i * period + period / 2 + period / 100)
        .collect();
    let during = whole.clone().within(&phases).unwrap();
    let (mut windows, mut covered) = (Duration::MAX, Duration::MAX);
    for _ in 0..5 {
        let started = Instant::now();
        costs.rebuild(&during);
        windows = windows.min(started.elapsed());
        let started = Instant::now();
        let coverage = during.coverage_with_totals(Some(costs.unfiltered()));
        covered = covered.min(started.elapsed());
        assert_eq!(coverage.windows, phases.len());
    }
    let in_windows = costs.samples();
    assert!(in_windows > 10_000);
    assert!(
        first < Duration::from_secs(2),
        "costs at the limits take {first:?}"
    );
    assert!(
        layout < Duration::from_secs(2),
        "the flame graph at the limits takes {layout:?}"
    );
    // what a small range costs follows the range, not the recording.
    assert!(
        small < Duration::from_millis(2),
        "a small range at the limits takes {small:?}"
    );
    // many windows cost what lies between them, not a search for each.
    assert!(
        windows < Duration::from_millis(100),
        "{FRAMES} windows at the limits take {windows:?}"
    );
    assert!(
        answers < Duration::from_millis(50),
        "answers at the limits take {answers:?}"
    );
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    format!(
        "| at the limits | - | {samples} | {} | {} | {:.0} ms (finish) | - | - | {:.1} ms | {:.1} ms (a tenth) | {:.2} ms |\n\n\
         at the limits: the flame graph of everything {:.1} ms; costs and flame graph of \
         a ten-thousandth of the clock {:.3} ms; costs of {FRAMES} windows that hold \
         {in_windows} samples {:.2} ms, their coverage {:.2} ms\n\n\
         drawing lists at 1536 px, median of 20 frames: full {:.3} ms ({full_bars} bars), \
         panning at 10x {:.3} ms ({zoom_bars} bars on average)\n\n{stopping}\n\n{dragging}",
        profile.path_count(),
        profile.symbols().len(),
        ms(finish),
        ms(first),
        ms(again),
        ms(answers),
        ms(layout),
        ms(small),
        ms(windows),
        ms(covered),
        ms(full_draw),
        ms(zoom_draw),
    )
}

const HEADER: &str = "\
| recording | input | samples | paths | functions | decode | rate | memory | costs | costs again | top and tree |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |";

#[test]
#[ignore = "run with `make scale`"]
fn large_recordings() {
    if cfg!(debug_assertions) {
        println!("a debug build measures nothing: run `make scale`");
        return;
    }
    let mut lines = vec![HEADER.to_owned()];
    {
        let text = folded(&stacks(250_000, 400_000, 6000, 60));
        lines.push(measure("folded", Format::Folded, text.as_bytes()).line);
    }
    {
        let text = perf(&stacks(110_000, 400_000, 6000, 60));
        let measured = measure("perf script", Format::PerfScript, text.as_bytes());
        assert_eq!(measured.profile.tracks().len(), 16);
        lines.push(measured.line);
    }
    lines.push(at_the_limits());
    println!("\n{}\n", lines.join("\n"));
}
