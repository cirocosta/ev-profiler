"""Compare an owned mutex fixture's runtime metric, native pprof and EV."""
import argparse
import json
from pathlib import Path
import re
import subprocess
from decimal import Decimal


def output(*args):
    return subprocess.check_output(args, text=True)


def main():
    if not __debug__:
        raise SystemExit("run the verifier without Python optimization")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", type=Path)
    parser.add_argument("stats", type=Path)
    parser.add_argument("--go", default="go")
    parser.add_argument("--ev-profiler", default="ev-profiler")
    parser.add_argument("--weights", default="ev-profiler-pprof-weights")
    args = parser.parse_args()
    match = re.fullmatch(
        r"fraction=(\d+) before=(\d+\.\d+) after=(\d+\.\d+) "
        r"delta=(\d+\.\d+) elapsed=(\d+\.\d+)\s*", args.stats.read_text()
    )
    assert match, "unexpected metric stats"
    fraction = int(match[1])
    before, after, delta, elapsed = map(Decimal, match.groups()[1:])
    assert abs(after - before - delta) <= Decimal("0.000000002")
    assert fraction in (0, 1, 10) and delta > 0 and elapsed > 0
    native = output(args.go, "tool", "pprof", "-symbolize=none", "-raw",
                    str(args.profile))
    assert "PeriodType: contentions count\nPeriod: 1\n" in native
    samples, locations = native.split("Locations\n", 1)
    assert "Samples:\ncontentions/count delay/nanoseconds\n" in samples
    leaf = set()
    focus = set()
    loc = None
    for line in locations.split("Mappings\n", 1)[0].splitlines():
        match = re.match(r"\s*(\d+):", line)
        if match:
            loc = int(match[1])
        if re.search(r"\ssync\.\(\*Mutex\)\.Unlock\s", line):
            leaf.add(loc)
        if re.search(r"\smain\.contend\s", line):
            focus.add(loc)
    rows = []
    for line in samples.splitlines():
        match = re.match(r"\s*(\d+)\s+(\d+):\s+([\d ]+)", line)
        if match:
            rows.append((int(match[1]), int(match[2]),
                         tuple(map(int, match[3].split()))))
    total = [sum(row[i] for row in rows) for i in range(2)]
    focused = [sum(row[i] for row in rows
                   if row[2] and row[2][0] in leaf
                   and focus.intersection(row[2])) for i in range(2)]
    raw = json.loads(output(args.weights, str(args.profile), "--json"))
    assert raw["sample_messages"] == len(rows)
    assert [(r["sample_type"], r["raw_unit"]) for r in raw["rows"]] == [
        ("contentions", "count"), ("delay", "nanoseconds")]
    assert [int(r["net_weight"]) for r in raw["rows"]] == total
    if fraction == 0:
        assert not rows and focused == [0, 0]
    else:
        assert all(v > 0 for v in focused)
        for track, expected in zip(("contentions", "delay"), focused):
            result = json.loads(output(
                args.ev_profiler, "top", str(args.profile), "--track",
                "prefix:" + track, "--focus", "main.contend", "--limit", "0",
                "--json"))
            actual = sum(row["own"] for row in result["functions"]["rows"]
                         if row["name"] == "sync.(*Mutex).Unlock")
            assert actual == expected, (track, actual, expected)
    print(f"{fraction},{delta},{elapsed},{len(rows)},{total[0]},"
          f"{total[1]},{focused[0]},{focused[1]}")


if __name__ == "__main__":
    main()
