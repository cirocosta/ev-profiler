"""Verify the owned scheduler histogram fixture against native and EV pprof."""
import argparse
import json
from pathlib import Path
import re
import subprocess


def main():
    if not __debug__:
        raise SystemExit("run the verifier without Python optimization")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", type=Path)
    parser.add_argument("stats", type=Path)
    parser.add_argument("--go", default="go")
    parser.add_argument("--ev-profiler", default="ev-profiler")
    args = parser.parse_args()
    match = re.fullmatch(r"before=(\d+) after=(\d+) delta=(\d+)\s*",
                         args.stats.read_text())
    assert match, "unexpected histogram stats"
    before, after, delta = map(int, match.groups())
    assert after - before == delta and 0 < delta < 80_000, (before, after, delta)
    native = subprocess.check_output(
        [args.go, "tool", "pprof", "-symbolize=none", "-raw", str(args.profile)],
        text=True,
    )
    samples, locations = native.split("Locations\n", 1)
    assert "Samples:\ncontentions/count delay/nanoseconds\n" in samples
    leaf = set()
    focus = set()
    for line in locations.splitlines():
        match = re.match(r"\s*(\d+):.*\s(runtime\.Gosched|main\.yieldLoop)\s", line)
        if match:
            (leaf if match[2] == "runtime.Gosched" else focus).add(int(match[1]))
    counts = [0, 0]
    for line in samples.splitlines():
        match = re.match(r"\s*(\d+)\s+(\d+):\s+([\d ]+)", line)
        if not match:
            continue
        stack = tuple(map(int, match[3].split()))
        if stack and stack[0] in leaf and focus.intersection(stack):
            counts[0] += int(match[1])
            counts[1] += int(match[2])
    assert counts[0] == 80_000 and counts[1] > 0, counts
    for track, expected in zip(("contentions", "delay"), counts):
        result = json.loads(subprocess.check_output([
            args.ev_profiler, "top", str(args.profile), "--track", "prefix:" + track,
            "--focus", "main.yieldLoop", "--limit", "0", "--json",
        ], text=True))
        actual = sum(row["own"] for row in result["functions"]["rows"]
                     if row["name"] == "runtime.Gosched")
        assert actual == expected, (track, actual, expected)
    print("process-wide histogram delta", delta)
    print("native/EV focused Gosched count, delay_ns", *counts)


if __name__ == "__main__":
    main()
