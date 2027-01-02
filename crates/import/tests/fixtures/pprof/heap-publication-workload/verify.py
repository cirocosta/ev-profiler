"""Verify only the seven captures from this owned laboratory fixture."""
import argparse
import json
from pathlib import Path
import re
import subprocess

NAMES = ("main.earlyBuffer", "main.laterBuffer")
TRACKS = ("alloc_objects", "alloc_space", "inuse_objects", "inuse_space")
STAGES = (
    "first", "second", "postgc1", "postgc2", "released_before_gc",
    "released_gc1", "released_gc2",
)
GC = (0, 0, 1, 2, 2, 3, 4)
EARLY = (1, 524288, 1, 524288)
LATER = (1, 1048576, 1, 1048576)
ZERO = (0, 0, 0, 0)
RELEASED = ((1, 524288, 0, 0), (1, 1048576, 0, 0))
EXPECTED = (
    (EARLY, ZERO), (EARLY, ZERO), (EARLY, LATER), (EARLY, LATER),
    (EARLY, LATER), RELEASED, RELEASED,
)


def native_values(go, file):
    raw = subprocess.check_output(
        [go, "tool", "pprof", "-symbolize=none", "-raw", str(file)], text=True
    )
    samples, locations = raw.split("Locations\n", 1)
    location_names = {}
    for line in locations.splitlines():
        match = re.match(r"\s*(\d+):.*\s(main\.(?:earlyBuffer|laterBuffer))\s", line)
        if match:
            location_names[int(match[1])] = match[2]
    values = {name: [0] * len(TRACKS) for name in NAMES}
    messages = dict.fromkeys(NAMES, 0)
    size_messages, size_weight = 0, 0
    last_alloc = None
    for line in samples.splitlines():
        match = re.match(r"\s*(\d+)\s+(\d+)\s+(\d+)\s+(\d+):\s+(\d+)(?:\s|$)", line)
        if match:
            last_alloc = int(match[2])
            if int(match[5]) in location_names:
                name = location_names[int(match[5])]
                messages[name] += 1
                values[name] = [a + int(b) for a, b in zip(values[name], match.groups()[:4])]
        elif last_alloc is not None and re.search(r"bytes:\[1048576\]", line):
            size_messages += 1
            size_weight += last_alloc
    return tuple(tuple(values[name]) for name in NAMES), messages, (size_messages, size_weight)


def main():
    if not __debug__:
        raise SystemExit("run the verifier without Python optimization")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture_dir", type=Path)
    parser.add_argument("--go", default="go")
    parser.add_argument("--ev-profiler", default="ev-profiler")
    parser.add_argument("--zero-size-class", choices=("present", "absent"),
                        help="optionally assert the producer-specific second-capture label")
    args = parser.parse_args()
    counters = re.findall(
        r"gc=(\d+) forced=(\d+) heap_alloc=\d+",
        (args.capture_dir / "stats.txt").read_text(),
    )
    assert tuple(tuple(map(int, pair)) for pair in counters) == tuple((n, n) for n in GC), counters
    for stage, expected in zip(STAGES, EXPECTED):
        file = args.capture_dir / (stage + ".pprof")
        actual, messages, native_size = native_values(args.go, file)
        assert actual == expected, (stage, actual, expected)
        if stage == "first":
            assert messages["main.laterBuffer"] == 0, messages
        if stage == "second":
            # The later site has a recorded zero-valued sample, not merely
            # an absent location. The independent raw numeric-label query
            # must retain the class without inventing positive weight.
            assert messages["main.laterBuffer"] == 1, messages
            if args.zero_size_class:
                assert native_size == ((1, 0) if args.zero_size_class == "present" else (0, 0)), native_size
            labels = json.loads(subprocess.check_output([
                args.ev_profiler, "pprof-num-labels", str(file), "--label-key", "bytes",
                "--sample-type", "alloc_space", "--limit", "0", "--json",
            ], text=True))
            size = [row for row in labels["rows"] if row["value"] == "1048576"]
            expected_size = [{"value": "1048576", "messages": native_size[0],
                              "weight": native_size[1]}] if native_size[0] else []
            assert size == expected_size, (native_size, size)
            print("second size-class messages, weight:", native_size)
        for index, track in enumerate(TRACKS):
            result = json.loads(subprocess.check_output([
                args.ev_profiler, "top", str(file), "--track", "prefix:" + track,
                "--limit", "0", "--json",
            ], text=True))
            rows = {row["name"]: row["own"] for row in result["functions"]["rows"]}
            weights = tuple(rows.get(name, 0) for name in NAMES)
            assert weights == tuple(row[index] for row in expected), (stage, track, weights)
        print(stage, actual, messages)


if __name__ == "__main__":
    main()
