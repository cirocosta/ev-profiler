"""Verify exact native task, emitter, timestamp and HTTP phase evidence."""
import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import re
import subprocess


PHASES = {
    "successful": {
        "admitted", "get-conn", "got-conn", "write-ok", "server-received",
        "release-headers", "first-byte", "headers", "release-body", "body-done",
    },
    "pre-write-failure": {"admitted", "get-conn", "request-error"},
    "buffered-write-failure": {
        "admitted", "get-conn", "got-conn", "write-ok",
        "underlying-write-error", "request-error",
    },
    "local-guard": {"guard-reject"},
}


def read_native(go, trace):
    task_types = {}
    marks = defaultdict(list)
    source = subprocess.check_output([go, "tool", "trace", "-d=parsed", trace], text=True)
    for line in source.splitlines():
        begin = re.fullmatch(
            r'M=-?\d+ P=-?\d+ G=-?\d+ TaskBegin Time=\d+ ID=(\d+) Parent=\d+ Type="([^"]+)"',
            line,
        )
        if begin and begin[2] in PHASES:
            assert begin[1] not in task_types
            task_types[begin[1]] = begin[2]
        log = re.fullmatch(
            r'M=-?\d+ P=-?\d+ G=(\d+) Log Time=(\d+) Task=(\d+) Category="http-phase" Message="([^"]+)"',
            line,
        )
        if log:
            g, at, task, phase = log.groups()
            marks[task].append((phase, int(g), int(at)))
    assert Counter(task_types.values()) == Counter(PHASES.keys())
    assert marks.keys() == task_types.keys()
    for task, rows in marks.items():
        assert Counter(p for p, _, _ in rows) == Counter(PHASES[task_types[task]])
    return task_types, marks


def read_ev(ev, elapsed, task=None):
    cmd = [ev, "marks", elapsed, "--format", "chrome-trace", "--limit", "0", "--json"]
    if task is not None:
        cmd += ["--go-task", task]
    output = json.loads(subprocess.check_output(cmd, text=True))
    origin = int(output["recording"]["origin_ns"])
    actors = {t["number"]: t["tid"] for t in output["recording"]["tracks"]}
    rows = output["marks"]["rows"]
    assert len(rows) == output["marks"]["total"]
    assert all(m["module"] == "go.log" and m["name"].startswith("http-phase=") for m in rows)
    return Counter(
        (m["go_task_id"], m["name"].removeprefix("http-phase="), actors[m["track"]],
         origin + m["at_ns"])
        for m in rows
    )


def main():
    if not __debug__:
        raise SystemExit("run without Python optimization")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace")
    parser.add_argument("elapsed")
    parser.add_argument("--pair-diagnostics", type=Path)
    parser.add_argument("--go", default="go")
    parser.add_argument("--ev-profiler", default="ev-profiler")
    args = parser.parse_args()
    task_types, native = read_native(args.go, args.trace)
    if args.pair_diagnostics:
        lines = args.pair_diagnostics.read_text().splitlines()
        actual, = [line for line in lines if line.startswith("go-trace: log pair check (")]
        assert actual == (
            "go-trace: log pair check (complete=2, start-only=1, end-only=0, "
            "duplicate=0, reversed=0, unattributed points=0)"
        )
        failed_task, = [task for task in task_types if task_types[task] == "pre-write-failure"]
        assert f"go-trace: log pair start-only example task={failed_task}" in lines
    expected = Counter((task, *mark) for task, rows in native.items() for mark in rows)
    assert read_ev(args.ev_profiler, args.elapsed) == expected
    for task, rows in native.items():
        assert read_ev(args.ev_profiler, args.elapsed, task) == Counter((task, *r) for r in rows)
        by_phase = {p: (g, ns) for p, g, ns in rows}
        timestamps = {p: ns for p, (_, ns) in by_phase.items()}
        mode = task_types[task]
        if mode == "successful":
            # These are fixture-controlled milestones, not guarantees that
            # different HTTP transports/fire-and-forget callbacks have
            # the same global ordering. Deliberately do not assert that
            # write-ok happens before server receipt or header arrival.
            ordered = ["admitted", "get-conn", "got-conn", "server-received",
                       "release-headers", "first-byte", "headers",
                       "release-body", "body-done"]
            times = [timestamps[p] for p in ordered]
            assert times == sorted(times)
            assert timestamps["got-conn"] <= timestamps["write-ok"]
            assert by_phase["admitted"][0] != by_phase["headers"][0]
            # For this HTTP/1 concrete transport, callbacks really do
            # emit from goroutines distinct from the request caller.
            assert by_phase["write-ok"][0] != by_phase["headers"][0]
            assert by_phase["first-byte"][0] != by_phase["headers"][0]
        elif mode == "pre-write-failure":
            assert timestamps["admitted"] <= timestamps["get-conn"] <= timestamps["request-error"]
        elif mode == "buffered-write-failure":
            ordered = ["admitted", "get-conn", "got-conn", "write-ok",
                       "underlying-write-error", "request-error"]
            times = [timestamps[p] for p in ordered]
            assert times == sorted(times)
            assert by_phase["write-ok"][0] == by_phase["underlying-write-error"][0]
        origin = min(timestamps.values())
        print(f"{mode} task={task} marks={len(rows)}")
        for p, g, ns in sorted(rows, key=lambda row: row[2]):
            print(f"  {p:<18} G={g:<4} +{ns-origin}ns")
    print(f"exact native and EV agreement: {sum(expected.values())} marks; {len(native)} tasks")


if __name__ == "__main__":
    main()
