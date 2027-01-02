"""Verify owned trace blocking intervals, stacks and EV Profiler occurrences."""
import argparse
from collections import defaultdict
from decimal import Decimal
import json
from pathlib import Path
import re
import subprocess

TRANSITION = re.compile(
    r"M=-?\d+ P=-?\d+ G=-?\d+ StateTransition Time=(-?\d+)"
    r" GoID=(\d+) (\w+)->(\w+) Reason=(.*)"
)


def native_rows(go, trace, source_lines):
    pending = {}
    complete = []
    unmatched = 0

    def accept(row):
        nonlocal unmatched
        if row is None:
            return
        at, g, before, after, reason, frames = row
        if before == "Running" and after == "Waiting":
            assert g not in pending
            pending[g] = (at, reason, tuple(frames))
        elif before == "Waiting" and after == "Runnable":
            entry = pending.pop(g, None)
            if entry is None:
                unmatched += 1
            else:
                start, reason, frames = entry
                complete.append((g, start, at, "Go block: " + reason
                                 if reason else "Go block", frames))

    with subprocess.Popen(
        [go, "tool", "trace", "-d=parsed", str(trace)],
        stdout=subprocess.PIPE, text=True,
    ) as proc:
        row = None
        target_stack = False
        frame_index = None
        for line in proc.stdout:
            if line.startswith("M="):
                accept(row)
                row, target_stack, frame_index = None, False, None
                match = TRANSITION.match(line)
                if match:
                    at, g, before, after, reason = match.groups()
                    row = (int(at), int(g), before, after, json.loads(reason), [])
            elif row is not None:
                if line == "TransitionStack=\n":
                    target_stack, frame_index = True, None
                elif line == "Stack=\n":
                    target_stack, frame_index = False, None
                elif target_stack and line.startswith("\t") and not line.startswith("\t\t") and " @ " in line:
                    name, pc = line.strip().rsplit(" @ ", 1)
                    frame_index = None
                    if name or int(pc, 16):
                        frame_index = len(row[-1])
                        row[-1].append((name or "PC " + pc, None))
                elif target_stack and line.startswith("\t\t") and frame_index is not None and source_lines:
                    file, lineno = line.strip().rsplit(":", 1)
                    if file and len(file.encode()) <= 16 << 10 and 0 < int(lineno) <= 2**32-1:
                        row[-1][frame_index] = (row[-1][frame_index][0], (file, int(lineno)))
                    frame_index = None
        accept(row)
        if proc.wait() != 0:
            raise RuntimeError("native trace reader failed")
    return sorted(complete), len(pending), unmatched


def converted_rows(path):
    data = json.loads(path.read_text(), parse_float=Decimal)
    stacks = defaultdict(list)
    active = {}
    rows = []
    for e in data["traceEvents"]:
        if e["ph"] not in ("B", "E"):
            continue
        g, at = e["tid"], Decimal(str(e["ts"])) * 1000
        assert at == int(at)
        at = int(at)
        if e["ph"] == "B":
            outer = e.get("cat") == "go.block" and g not in active
            if outer:
                active[g] = (at, e["name"], [])
            elif g in active:
                assert e.get("cat") == "go.block"
                args = e.get("args", {})
                site = ((args["ev_profiler_source_file"], args["ev_profiler_source_line"])
                        if "ev_profiler_source_file" in args else None)
                active[g][2].append((e["name"], site))
            stacks[g].append(outer)
        else:
            assert stacks[g]
            if stacks[g].pop():
                start, name, frames = active.pop(g)
                rows.append((g, start, at, name, tuple(reversed(frames))))
    assert not active and not any(stacks.values())
    return sorted(rows)


def verify_occurrences(ev, path, rows):
    for name in sorted({r[3] for r in rows}):
        result = json.loads(subprocess.check_output([
            ev, "spans", str(path), "--track", "all", "--during",
            name, "--limit", "0", "--json",
        ], text=True))
        origin = int(result["recording"]["origin_ns"])
        tracks = {t["number"]: t["tid"] for t in result["recording"]["tracks"]}
        actual = sorted((tracks[r["track"]], origin+r["range_ns"][0], origin+r["range_ns"][1])
                        for r in result["occurrences"]["rows"])
        expected = sorted(r[:3] for r in rows if r[3] == name)
        assert actual == expected, (name, actual[:5], expected[:5])


def main():
    if not __debug__:
        raise SystemExit("run verifier without Python optimization")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    parser.add_argument("converted", type=Path)
    parser.add_argument("--go", default="go")
    parser.add_argument("--ev-profiler", default="ev-profiler")
    parser.add_argument("--source-lines", action="store_true")
    parser.add_argument("--diagnostics", type=Path)
    parser.add_argument("--raw-only", action="store_true",
                        help="skip EV occurrence queries for large replay fixtures")
    args = parser.parse_args()
    native, incomplete, unmatched = native_rows(args.go, args.trace, args.source_lines)
    actual = converted_rows(args.converted)
    assert len(native) == len(actual), (len(native), len(actual))
    for i, (a, b) in enumerate(zip(native, actual)):
        assert a == b, (i, a, b)
    if args.diagnostics:
        match = re.search(r"blocks \(unmatched entries=(\d+), unmatched exits=(\d+), complete without stack=(\d+)\)", args.diagnostics.read_text())
        got = tuple(map(int, match.groups())) if match else (0, 0, 0)
        assert got == (incomplete, unmatched, sum(not row[4] for row in native)), got
    if not args.raw_only:
        verify_occurrences(args.ev_profiler, args.converted, native)
    print(f"{args.trace.name}: {len(native)} exact completed blocks; "
          f"{incomplete} incomplete entries, {unmatched} unmatched exits")


if __name__ == "__main__":
    main()
