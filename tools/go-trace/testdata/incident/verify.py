"""Cross-check the owned incident with the native reader and actual EV CLI."""
import argparse
import collections
import json
from pathlib import Path
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from verify_state import native_rows, converted_rows, verify_occurrences


def run_json(*argv):
    return json.loads(subprocess.check_output(argv, text=True))


def read_native(go, capture):
    text = subprocess.check_output([go, "tool", "trace", "-d=parsed", capture], text=True)
    rows = collections.defaultdict(dict)
    regions = collections.defaultdict(dict)
    points = []
    for line in text.splitlines():
        match = re.fullmatch(
            r'M=-?\d+ P=-?\d+ G=(\d+) Log Time=(\d+) Task=(\d+) Category="phase" Message="(accepted|started|completed)"',
            line,
        )
        if match:
            g, at, task, phase = match.groups()
            assert phase not in rows[task]
            rows[task][phase] = (int(g), int(at))
        match = re.fullmatch(
            r'M=-?\d+ P=-?\d+ G=(\d+) Region(Begin|End) Time=(\d+) Task=(\d+) Type="request\.(slow|queued)"',
            line,
        )
        if match:
            g, edge, at, task, mode = match.groups()
            assert edge not in regions[task]
            regions[task][edge] = (int(g), int(at), mode)
        match = re.fullmatch(r"M=-?\d+ P=-?\d+ G=(-?\d+) StackSample Time=(\d+)", line)
        if match:
            points.append(tuple(map(int, match.groups())))
    return rows, regions, points


def overlaps(rows, actor, start, end):
    return sorted(
        (max(a, start), min(b, end), name)
        for g, a, b, name, _ in rows if g == actor and a < end and b > start
    )


def main():
    if not __debug__:
        raise SystemExit("run without Python optimization")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    parser.add_argument("pprof", type=Path)
    parser.add_argument("elapsed", type=Path)
    parser.add_argument("points", type=Path)
    parser.add_argument("--go", default="go")
    parser.add_argument("--ev-profiler", default="ev-profiler")
    args = parser.parse_args()
    go, ev = args.go, args.ev_profiler
    tasks, regions, samples = read_native(go, args.trace)
    assert len(tasks) == len(regions) == 2
    assert set(tasks) == set(regions)
    assert {r["Begin"][2] for r in regions.values()} == {"slow", "queued"}
    converted = {}
    for kind in ("block", "runnable"):
        native, _, _ = native_rows(go, args.trace, False, kind)
        actual = converted_rows(args.elapsed, kind)
        assert actual == native
        verify_occurrences(ev, args.elapsed, native)
        converted[kind] = actual
    marks = run_json(ev, "marks", args.elapsed, "--format", "chrome-trace", "--limit", "0", "--json")
    origin = int(marks["recording"]["origin_ns"])
    tracks = {t["number"]: t["tid"] for t in marks["recording"]["tracks"]}
    expected_marks = sorted(
        (task, phase, g, at) for task, phases in tasks.items()
        for phase, (g, at) in phases.items()
    )
    assert all(m["name"].startswith("phase=") for m in marks["marks"]["rows"])
    actual_marks = sorted(
        (m["go_task_id"], m["name"].removeprefix("phase="), tracks[m["track"]], origin + m["at_ns"])
        for m in marks["marks"]["rows"]
    )
    assert expected_marks == actual_marks and len(actual_marks) == marks["marks"]["total"] == 6
    point_summary = run_json(ev, "summary", args.points, "--format", "perf-script", "--track", "all", "--json")
    point_origin = int(point_summary["recording"]["origin_ns"])
    point_extent = point_summary["recording"]["duration_ns"]
    assert point_summary["selection"]["weight"] == len(samples)
    # EV's point extent is exclusive: the final point at extent-1 must
    # remain selectable, even if a request region ends after that point.
    assert point_origin == min(at for _, at in samples)
    assert point_extent == max(at for _, at in samples) - point_origin + 1
    last = run_json(ev, "top", args.points, "--format", "perf-script", "--track", "all",
                    "--range", f"{point_extent-1}ns..{point_extent}ns", "--json")
    assert last["selection"]["weight"] == sum(
        at == point_origin + point_extent - 1 for _, at in samples
    )
    label_raw = subprocess.check_output(
        [go, "tool", "pprof", "-symbolize=none", "-sample_index=samples", "-tags", args.pprof], text=True
    )
    labels = {label: int(count) for count, label in re.findall(r"^\s+(\d+) \([\d.]+%\): (slow|queued)$", label_raw, re.M)}
    assert labels.keys() == {"slow", "queued"}
    results = []
    for task, phases in sorted(tasks.items()):
        assert set(phases) == {"accepted", "started", "completed"}
        dispatcher, accepted = phases["accepted"]
        worker, started = phases["started"]
        completed_actor, completed = phases["completed"]
        region_actor, begin, mode = regions[task]["Begin"]
        end_actor, end, end_mode = regions[task]["End"]
        assert dispatcher != worker and worker == completed_actor == region_actor == end_actor
        assert mode == end_mode and accepted <= started <= begin < end <= completed
        number, = [n for n, tid in tracks.items() if tid == worker]
        occurrence = run_json(
            ev, "spans", args.elapsed, "--format", "chrome-trace", "--track", str(number),
            "--during", f"request.{mode}", "--limit", "0", "--json"
        )
        row, = occurrence["occurrences"]["rows"]
        assert occurrence["occurrences"]["total"] == 1 and row["track"] == number
        assert [int(occurrence["recording"]["origin_ns"]) + n for n in row["range_ns"]] == [begin, end]
        assert row["weight"] == end - begin
        block = overlaps(converted["block"], worker, begin, end)
        runnable = overlaps(converted["runnable"], worker, begin, end)
        spans = sorted(block + runnable)
        assert all(a[1] <= b[0] for a, b in zip(spans, spans[1:]))
        resource = sum(b-a for a, b, _ in block)
        scheduler = sum(b-a for a, b, _ in runnable)
        assert resource + scheduler <= end - begin
        lo, hi = max(0, begin - point_origin), min(point_extent, end - point_origin)
        assert lo < hi
        counts = []
        for selector, native_count in (
            ("all", sum(begin <= at < end for _, at in samples)),
            (f"prefix:Go trace G={worker} ", sum(g == worker and begin <= at < end for g, at in samples)),
        ):
            query = run_json(ev, "top", args.points, "--format", "perf-script", "--track", selector,
                             "--range", f"{lo}ns..{hi}ns", "--json")
            assert query["selection"]["weight"] == native_count
            counts.append(native_count)
        label = run_json(ev, "summary", args.pprof, "--pprof-keep-label", f"request={mode}",
                         "--track", "1", "--json")["selection"]["weight"]
        assert label == labels[mode]
        results.append(dict(
            request=mode, task=task, dispatcher=dispatcher, worker=worker,
            end_to_end_ns=completed-accepted, admission_to_start_ns=started-accepted,
            worker_region_ns=end-begin, observed_resource_wait_ns=resource,
            observed_runnable_wait_ns=scheduler, remaining_region_ns=end-begin-resource-scheduler,
            cpu_points_all_actors=counts[0], cpu_points_worker=counts[1],
            pprof_label_samples=label,
        ))
    slow, = [r for r in results if r["request"] == "slow"]
    queued, = [r for r in results if r["request"] == "queued"]
    assert slow["worker"] == queued["worker"]
    assert slow["observed_resource_wait_ns"] > 0
    assert queued["admission_to_start_ns"] > slow["admission_to_start_ns"]
    assert all(r["observed_runnable_wait_ns"] > 0 and r["cpu_points_worker"] > 0 for r in results)
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
