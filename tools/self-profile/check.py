"""Check every format against costs counted here from the generated tree.

Writes small recordings with generate.py, asks the profiler about each one
and compares the answers with an independent count. The count shares no code
with the profiler, so a wrong answer in one reader or query stands out.

    python3 tools/self-profile/check.py target/release/ev-profiler [--samples N]
"""

import argparse
import gzip
import json
import re
import subprocess
import sys
import tempfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import generate

MS = generate.STEP_NS
# the weight of one sample, and whether the samples are split over threads.
SAMPLED = {
    "folded": (1, False),
    "perf": (1, True),
    "sample": (1, False),
    "cpuprofile": (1, False),
    "firefox": (1, True),
    "speedscope": (MS, False),
    "instruments": (MS, True),
    "pprof": (MS, False),
}


def count_samples(tree, samples, weight):
    """Weight per call path, root first."""
    paths = Counter()
    for node, times in Counter(samples).items():
        paths[tuple(generate.name(tree.function[n]) for n in tree.stack(node)[::-1])] += (
            times * weight
        )
    return paths


def count_spans(tree, samples):
    """What write_chrome's clock charges to each open stack, in ns."""
    paths, open_ = Counter(), []
    for node in [*samples, None]:
        stack = [] if node is None else tree.stack(node)[::-1]
        keep = 0
        while keep < min(len(open_), len(stack)) and open_[keep] == stack[keep]:
            keep += 1
        # one microsecond passes before each end and before each begin.
        while len(open_) > keep:
            paths[tuple(open_)] += 1000
            open_.pop()
        for n in stack[keep:]:
            if open_:
                paths[tuple(open_)] += 1000
            open_.append(n)
    named = Counter()
    for path, weight in paths.items():
        named[tuple(generate.name(tree.function[n]) for n in path)] += weight
    return named


def functions(paths):
    """Own and total per function; recursion counts a stack once."""
    own, total = Counter(), Counter()
    for path, weight in paths.items():
        own[path[-1]] += weight
        for function in set(path):
            total[function] += weight
    return {f: (own[f], total[f]) for f in total}


def inclusive(paths):
    """Own and total per call path."""
    total = Counter()
    for path, weight in paths.items():
        for end in range(1, len(path) + 1):
            total[path[:end]] += weight
    return {p: (paths.get(p, 0), total[p]) for p in total}


def share(part, whole):
    """A share as the text output prints it."""
    hundredths = (part * 20_000 + whole) // (2 * whole)
    if part and not hundredths:
        return "<0.01%"
    if part < whole:
        hundredths = min(hundredths, 9999)
    return f"{hundredths // 100}.{hundredths % 100:02}%"


class Check:
    def __init__(self, binary, kind, path):
        self.binary, self.kind, self.path = binary, kind, path
        self.count, self.failed = 0, []

    def run(self, command, *options, path=None):
        call = [self.binary, command, *([path or self.path] if command != "diff" else []), *options]
        done = subprocess.run(call, capture_output=True, text=True, timeout=60)
        if done.returncode:
            raise RuntimeError(f"{' '.join(map(str, call))}: {done.returncode}: {done.stderr}")
        return done.stdout

    def ask(self, command, *options, **more):
        return json.loads(self.run(command, *options, "--json", **more))

    def same(self, what, got, want):
        self.count += 1
        if got != want:
            if isinstance(got, dict) and isinstance(want, dict):
                keys = [k for k in {**got, **want} if got.get(k) != want.get(k)]
                got, want = [{k: d.get(k) for k in keys[:3]} for d in (got, want)]
            self.failed.append(f"{self.kind}: {what}: got {str(got)[:600]}, want {str(want)[:600]}")

    def top(self, *options, **more):
        """Own and total per name; a name can have several definitions."""
        rows = self.ask("top", "--limit", "0", *options, **more)["functions"]["rows"]
        order = [(-row["own"], -row["total"]) for row in rows]
        self.same(f"order of top {options}", order, sorted(order))
        return rows

    def costs(self, what, paths, *options, **more):
        """Compare top, tree, stacks, callers and folded with PATHS."""
        whole = sum(paths.values())
        rows = self.top(*options, **more)
        want = functions(paths)
        if self.kind == "cpuprofile":
            # v8 states a line per node here, so one name is many functions
            # and only own costs can be added.
            got = Counter()
            for row in rows:
                got[row["name"]] += row["own"]
            self.same(f"own of {what}", +got, +Counter({f: o for f, (o, _) in want.items()}))
        else:
            got = {row["name"]: (row["own"], row["total"]) for row in rows}
            self.same(f"rows of {what}", len(rows), len(got))
            self.same(f"top of {what}", got, want)

        every = ("--min", "0", "--limit", "0", "--depth", "1024")
        got, above = {}, []
        for row in self.ask("tree", *every, *options, **more)["tree"]["rows"]:
            del above[row["depth"] :]
            above.append(row["name"])
            own, total = got.get(tuple(above), (0, 0))
            got[tuple(above)] = own + row["own"], total + row["total"]
        self.same(f"tree of {what}", got, inclusive(paths))

        got = Counter()
        for row in self.ask("stacks", *every[2:], *options, **more)["stacks"]["rows"]:
            got[tuple(f["name"] for f in reversed(row["frames"]))] += row["own"]
        self.same(f"stacks of {what}", dict(got), dict(paths))

        rows = self.ask("callers", *every[:4], "--depth", "1", *options, **more)["callers"]["rows"]
        self.same(f"callers of {what}", sum(row["weight"] for row in rows), whole)

        got = Counter()
        for line in self.run("folded", *options, **more).splitlines():
            stack, weight = line.rsplit(" ", 1)
            got[tuple(stack.split(";"))] += int(weight)
        self.same(f"folded of {what}", dict(got), dict(paths))

    def text(self, options):
        """The shares printed as text are the ones in the JSON."""
        answer = self.ask("top", "--limit", "50", *options)
        whole = answer["selection"]["weight"]
        want = [
            (share(row["own"], whole), share(row["total"], whole), row["name"])
            for row in answer["functions"]["rows"]
        ]
        got = re.findall(
            r"^ .*?(<?[\d.]+%) .*?(<?[\d.]+%)  (\S+)",
            self.run("top", "--limit", "50", *options),
            re.MULTILINE,
        )
        self.same("shares in text", got, want)

    def relations(self, paths, options, scratch):
        """Answers that must agree with each other whatever the format."""
        some = "::method_1"
        keep = {p: w for p, w in paths.items() if any(some in f for f in p)}
        drop = {p: w for p, w in paths.items() if p not in keep}
        self.costs("--focus", keep, "--focus", some, *options)
        self.costs("--ignore", drop, "--ignore", some, *options)
        short = Counter()
        for path, weight in paths.items():
            left = tuple(f for f in path if some not in f)
            short[left or ("[skipped]",)] += weight
        self.costs("--skip", short, "--skip", f"function:{some}", *options)

        rows = self.ask(
            "diff", self.path, self.path, "--sort", "weight", "--limit", "0", *options
        )["diff"]["rows"]
        moved = [r for r in rows if r["before"] != r["after"]]
        self.same("diff with itself", moved, [])

        again = scratch / f"{self.kind}.folded"
        again.write_text(self.run("folded", *options))
        rows = self.top(path=again)
        want = functions(paths)
        self.same("top of folded", {r["name"]: (r["own"], r["total"]) for r in rows}, want)

        packed = scratch / f"{self.kind}.gz"
        packed.write_bytes(gzip.compress(self.path.read_bytes(), 1))
        plain, unpacked = (
            self.ask("top", "--limit", "0", *options, path=p)
            for p in (self.path, packed)
        )
        del plain["recording"]["path"], unpacked["recording"]["path"]
        self.same("gzip", unpacked, plain)


def check(binary, kind, count, scratch):
    tree = generate.Tree()
    samples = tree.samples(count)
    target, write, _ = generate.WRITERS[kind]
    path = scratch / target
    mode = {"mode": "wb"} if kind == "pprof" else {"mode": "w", "encoding": "utf-8"}
    with open(path, **mode) as out:
        write(tree, samples, out)

    checks = Check(binary, kind, path)
    if kind == "chrome":
        paths, options = count_spans(tree, samples), ()
    else:
        weight, threads = SAMPLED[kind]
        paths = count_samples(tree, samples, weight)
        options = ("--track", "all") if threads else ()
        for thread in range(generate.THREADS if threads else 0):
            mine = count_samples(tree, samples[thread :: generate.THREADS], weight)
            checks.costs(f"thread {thread}", mine, "--track", str(thread + 1))
    checks.costs("everything", paths, *options)
    checks.text(options)
    checks.relations(paths, options, scratch)

    length = checks.ask("summary")["recording"]["duration_ns"]
    if length:
        # a cut off the sample grid: intervals have to be split there.
        cut, got = length // 2 + 333, Counter()
        for part in (f"..{cut}ns", f"{cut}ns.."):
            for row in checks.top("--range", part, *options):
                got[row["name"]] += row["own"]
        want = Counter({f: own for f, (own, _) in functions(paths).items()})
        checks.same("own of two halves", +got, +want)
    return checks


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("binary", type=Path)
    parser.add_argument("formats", nargs="*", help=" ".join(generate.WRITERS))
    parser.add_argument("--samples", type=int, default=2000, help="samples in each recording")
    parser.add_argument("--jobs", type=int, default=3, help="formats checked at once")
    args = parser.parse_args()
    if unknown := set(args.formats) - set(generate.WRITERS):
        parser.error(f"unknown format: {' '.join(sorted(unknown))}")
    if args.samples < generate.THREADS:
        parser.error(f"--samples must be at least {generate.THREADS}, one for each thread")
    failed = False
    with tempfile.TemporaryDirectory() as scratch, ThreadPoolExecutor(args.jobs) as pool:
        for checks in pool.map(
            lambda kind: check(args.binary.resolve(), kind, args.samples, Path(scratch)),
            args.formats or generate.WRITERS,
        ):
            print(f"{checks.kind}: {checks.count} checks, {len(checks.failed)} failed")
            for failure in checks.failed:
                print(f"  {failure}")
                failed = True
    sys.exit(failed)


if __name__ == "__main__":
    main()
