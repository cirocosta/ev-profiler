"""Compare native Go raw rows and EV Profiler for the owned size fixture."""
import argparse
import json
from pathlib import Path
import re
import subprocess

# Expected on the tested Linux/amd64 Go runtimes, not a universal allocator ABI.
CLASSES = {48: 3, 64: 1, 80: 2, 1024: 1, 1152: 1}
TRACKS = ("alloc_objects", "alloc_space", "inuse_objects", "inuse_space")


def main():
    if not __debug__:
        raise SystemExit("run without Python optimization")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", type=Path)
    parser.add_argument("--go", default="go")
    parser.add_argument("--ev-profiler", default="ev-profiler")
    args = parser.parse_args()
    raw = subprocess.check_output(
        [args.go, "tool", "pprof", "-symbolize=none", "-raw", str(args.profile)],
        text=True,
    )
    samples, locations = raw.split("Locations\n", 1)
    leaf_ids = {
        int(m[1]) for line in locations.splitlines()
        if (m := re.match(r"\s*(\d+):.*\smain\.allocate\s", line))
    }
    assert len(leaf_ids) == 1, leaf_ids
    rows = {}
    stack = None
    weights = None
    stacks = set()
    focused_rows = 0
    for line in samples.splitlines():
        row = re.match(r"\s*(\d+)\s+(\d+)\s+(\d+)\s+(\d+):\s+([\d ]+)", line)
        if row:
            weights = tuple(map(int, row.groups()[:4]))
            stack = tuple(map(int, row[5].split()))
            focused_rows += int(stack[0] in leaf_ids)
        elif stack and stack[0] in leaf_ids:
            label = re.search(r"bytes:\[(\d+)\]", line)
            if label:
                size = int(label[1])
                assert size not in rows, size
                rows[size] = weights
                stacks.add(stack)
                stack = None
    expected = {size: (n, n * size, n, n * size) for size, n in CLASSES.items()}
    assert rows == expected, (rows, expected)
    assert focused_rows == len(expected), focused_rows
    assert len(stacks) == 1, stacks

    def own(track, size=None):
        cmd = [args.ev_profiler, "top", str(args.profile), "--track",
               "prefix:" + track, "--focus", "main.allocate", "--limit", "0", "--json"]
        if size is not None:
            cmd.extend(("--pprof-keep-num-label", f"bytes={size}"))
        result = json.loads(subprocess.check_output(cmd, text=True))
        return sum(row["own"] for row in result["functions"]["rows"]
                   if row["name"] == "main.allocate")

    for i, track in enumerate(TRACKS):
        assert own(track) == sum(row[i] for row in expected.values()), track
        for size, row in expected.items():
            assert own(track, size) == row[i], (track, size, row[i])
    print("one recorded stack:", next(iter(stacks)))
    for size, row in sorted(rows.items()):
        print(size, *row)
    print("total", *(sum(row[i] for row in rows.values()) for i in range(len(TRACKS))))
    print("native and EV Profiler agree on 24 focused measurements")


if __name__ == "__main__":
    main()
