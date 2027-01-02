"""Write one large synthetic recording per supported format.

The recordings share one call tree, drawn from a fixed seed, so every run
writes the same bytes and formats can be compared with each other. Names,
paths and addresses are invented. Only the standard library is used.

    python3 tools/self-profile/generate.py DIR [--samples N] [FORMAT...]
"""

import argparse
import gzip
import json
import random
import struct
import sys
from concurrent.futures import ProcessPoolExecutor, as_completed
from pathlib import Path

FUNCTIONS = 4000
NODES = 60_000
DEPTH = 48
THREADS = 4
STEP_NS = 1_000_000


class Tree:
    """A call tree: each node has a parent, a function and a line."""

    def __init__(self, shallow=False):
        rng = random.Random(7)
        self.parent, self.function, self.line = [-1], [0], [1]
        depth = [1]
        last = 0
        for node in range(1, NODES):
            # mostly grow the newest path, as deep programs do.
            above = last if rng.random() < 0.8 else rng.randrange(node)
            if shallow:
                above = 0
            while depth[above] >= DEPTH:
                above = self.parent[above]
            self.parent.append(above)
            self.function.append(rng.randrange(1, FUNCTIONS))
            self.line.append(rng.randrange(1, 900))
            depth.append(depth[above] + 1)
            last = node
        self.rng = rng

    def samples(self, count):
        """Nodes, with runs of one stack as a busy loop gives."""
        rng, out = random.Random(11), []
        while len(out) < count:
            node = int(NODES * rng.random() ** 2)
            out.extend([node] * rng.randrange(1, 4))
        return out[:count]

    def stack(self, node):
        """Nodes from the leaf to the root."""
        out = []
        while node >= 0:
            out.append(node)
            node = self.parent[node]
        return out


def name(function):
    return f"app::module_{function % 97}::Widget<{function % 13}>::method_{function}"


def file(function):
    return f"/work/app/src/module_{function % 97}.rs"


def write_folded(tree, samples, out):
    for node in samples:
        out.write(";".join(name(tree.function[n]) for n in reversed(tree.stack(node))))
        out.write(" 1\n")


def write_perf(tree, samples, out):
    for i, node in enumerate(samples):
        at, thread = (i // THREADS + 1) * STEP_NS, i % THREADS
        out.write(
            f"app 100/{100 + thread} {at // 10**9}.{at % 10**9:09}: 1000000 cpu-clock:u:\n"
        )
        for n in tree.stack(node):
            f = tree.function[n]
            out.write(f"\t{0x400000 + f * 64:x} {name(f)}+0x{tree.line[n]:x} (/work/app/bin)\n")
        out.write("\n")


def write_sample(tree, samples, out):
    total = [0] * NODES
    for node in samples:
        total[node] += 1
    children = [[] for _ in range(NODES)]
    for node in range(NODES - 1, 0, -1):
        total[tree.parent[node]] += total[node]
        children[tree.parent[node]].append(node)
    out.write(
        "Analysis of sampling app (pid 1) every 1 millisecond\n"
        "Process:         app [1]\nReport Version:  7\n----\n\nCall graph:\n"
    )
    out.write(f"    {total[0]} Thread_1   DispatchQueue_1: com.apple.main-thread  (serial)\n")
    todo = [(0, 1)]
    while todo:
        node, depth = todo.pop()
        if not total[node]:
            continue
        f = tree.function[node]
        out.write(
            f"    {'+ ' + '  ' * (depth - 1)}{total[node]} {name(f)}  (in app) + "
            f"{tree.line[node]}  [0x{0x400000 + f * 64:x}]  module_{f % 97}.rs:{tree.line[node]}\n"
        )
        todo.extend((child, depth + 1) for child in children[node])
    out.write("\nTotal number in stack (recursive counted multiple, when >=5):\n\n")


def write_chrome(tree, samples, out):
    out.write('{"traceEvents":[\n')
    out.write('{"ph":"M","pid":1,"tid":1,"name":"thread_name","args":{"name":"main"}}')
    open_, clock = [], 0
    for node in samples:
        stack, keep = tree.stack(node)[::-1], 0
        while keep < min(len(open_), len(stack)) and open_[keep] == stack[keep]:
            keep += 1
        for _ in open_[keep:]:
            clock += 1
            out.write(f',\n{{"ph":"E","pid":1,"tid":1,"ts":{clock}}}')
        for n in stack[keep:]:
            clock += 1
            f = tree.function[n]
            out.write(
                f',\n{{"ph":"B","pid":1,"tid":1,"ts":{clock},"cat":"app",'
                f'"name":"{name(f)}","args":{{"file":"{file(f)}","line":{tree.line[n]}}}}}'
            )
        open_ = stack
    for _ in open_:
        clock += 1
        out.write(f',\n{{"ph":"E","pid":1,"tid":1,"ts":{clock}}}')
    out.write("\n]}\n")


def write_cpuprofile(tree, samples, out):
    children = [[] for _ in range(NODES)]
    for node in range(1, NODES):
        children[tree.parent[node]].append(node + 1)
    nodes = [
        {
            "id": n + 1,
            "callFrame": {
                "functionName": name(tree.function[n]),
                "scriptId": str(tree.function[n] % 97),
                "url": f"file://{file(tree.function[n])}",
                "lineNumber": tree.line[n],
                "columnNumber": 4,
            },
            "children": children[n],
        }
        for n in range(NODES)
    ]
    doc = {
        "nodes": nodes,
        "startTime": 0,
        "endTime": len(samples) * 1000,
        "samples": [n + 1 for n in samples],
        "timeDeltas": [1000] * len(samples),
    }
    json.dump(doc, out, separators=(",", ":"))


def write_firefox(tree, samples, out):
    strings = [name(f) for f in range(FUNCTIONS)] + ["app"]
    # the line of a frame is one of the file of its function.
    files = {path: len(strings) + n for n, path in enumerate(sorted(map(file, range(97))))}
    strings += files
    threads = []
    for thread in range(THREADS):
        mine = samples[thread::THREADS]
        threads.append(
            {
                "name": f"thread {thread}",
                "processName": "app",
                "pid": "1",
                "tid": str(thread + 1),
                "samples": {
                    "length": len(mine),
                    "stack": mine,
                    "time": list(range(1, len(mine) + 1)),
                    "weight": None,
                    "weightType": "samples",
                },
            }
        )
    doc = {
        "meta": {"preprocessedProfileVersion": 58, "symbolicated": True, "interval": 1},
        "shared": {"stringArray": strings},
        "threads": threads,
    }
    for thread in threads:
        thread["resourceTable"] = {"length": 1, "name": [FUNCTIONS]}
        thread["funcTable"] = {
            "length": FUNCTIONS,
            "name": list(range(FUNCTIONS)),
            "resource": [0] * FUNCTIONS,
            "fileName": [files[file(f)] for f in range(FUNCTIONS)],
        }
        thread["frameTable"] = {"length": NODES, "func": tree.function, "line": tree.line}
        thread["stackTable"] = {
            "length": NODES,
            "frame": list(range(NODES)),
            "prefix": [None] + tree.parent[1:],
        }
    json.dump(doc, out, separators=(",", ":"))


def write_speedscope(tree, samples, out):
    doc = {
        "$schema": "https://www.speedscope.app/file-format-schema.json",
        "shared": {
            "frames": [
                {"name": name(f), "file": file(f), "line": f + 1} for f in range(FUNCTIONS)
            ]
        },
        "profiles": [
            {
                "type": "sampled",
                "name": "main",
                "unit": "milliseconds",
                "startValue": 0,
                "endValue": len(samples),
                "samples": [[tree.function[n] for n in tree.stack(s)[::-1]] for s in samples],
                "weights": [1] * len(samples),
            }
        ],
    }
    json.dump(doc, out, separators=(",", ":"))


def write_instruments(tree, samples, out):
    ids = {}

    def element(key, tag, attributes, body=""):
        """An element the first time, and a reference to it afterwards."""
        if key in ids:
            return f'<{tag} ref="{ids[key]}"/>'
        ids[key] = len(ids) + 1
        text = body() if callable(body) else body
        return f'<{tag} id="{ids[key]}"{attributes}>{text}</{tag}>'

    def frame(n):
        f = tree.function[n]
        line = tree.line[n]
        label = name(f).replace("<", "&lt;").replace(">", "&gt;")

        def body():
            binary = element("bin", "binary", ' name="app" arch="arm64" path="/work/app/bin"')
            path = element(("path", f % 97), "path", "", file(f))
            return f'{binary}<source line="{line}">{path}</source>'

        address = f' name="{label}" addr="0x{0x100000000 + f * 4096 + line:x}"'
        return element(("frame", f, line), "frame", address, body)

    columns = (
        ("time", "sample-time"),
        ("thread", "thread"),
        ("process", "process"),
        ("core", "core"),
        ("thread-state", "thread-state"),
        ("weight", "weight"),
        ("stack", "tagged-backtrace"),
    )
    out.write(
        '<?xml version="1.0"?>\n<trace-query-result>\n'
        "<node xpath='//trace-toc[1]/run[1]/data[1]/table[1]'>"
        '<schema name="time-profile">'
    )
    for mnemonic, kind in columns:
        out.write(
            f"<col><mnemonic>{mnemonic}</mnemonic><name>{mnemonic}</name>"
            f"<engineering-type>{kind}</engineering-type></col>"
        )
    out.write("</schema>")
    process = ("process", "process", ' fmt="app (1)"', '<pid fmt="1">1</pid>')
    for i, node in enumerate(samples):
        at, thread = (i // THREADS + 1) * STEP_NS, i % THREADS + 1
        who = element(
            ("thread", thread),
            "thread",
            f' fmt="app (0x{thread:x}) (app, pid: 1)"',
            lambda t=thread: f'<tid fmt="0x{t:x}">{t}</tid>{element(*process)}',
        )
        cells = (
            f'<sample-time id="t{i}">{at}</sample-time>',
            who,
            element(*process),
            element(("core", thread), "core", f' fmt="CPU {thread}"', str(thread)),
            element("state", "thread-state", ' fmt="Running"', "Running"),
            element("weight", "weight", ' fmt="1.00 ms"', str(STEP_NS)),
            element(
                ("stack", node),
                "tagged-backtrace",
                "",
                lambda n=node: "".join(frame(x) for x in tree.stack(n)),
            ),
        )
        out.write(f"<row>{''.join(cells)}</row>\n".replace(f'id="t{i}"', f'id="{10**8 + i}"'))
    out.write("</node></trace-query-result>\n")


def varint(value):
    out = bytearray()
    while value > 127:
        out.append(value & 127 | 128)
        value >>= 7
    out.append(value)
    return bytes(out)


def number(field, value):
    return varint(field << 3) + varint(value)


def message(field, body):
    return varint(field << 3 | 2) + varint(len(body)) + body


def write_pprof(tree, samples, out):
    strings = {"": 0}

    def text(value):
        return strings.setdefault(value, len(strings))

    body = bytearray()
    for kind, unit in (("samples", "count"), ("cpu", "nanoseconds")):
        body += message(1, number(1, text(kind)) + number(2, text(unit)))
    for node in samples:
        ids = b"".join(varint(n + 1) for n in tree.stack(node))
        values = varint(1) + varint(STEP_NS)
        body += message(2, message(1, ids) + message(2, values))
    for n in range(NODES):
        line = number(1, tree.function[n] + 1) + number(2, tree.line[n])
        body += message(4, number(1, n + 1) + number(3, 0x400000 + n * 4) + message(4, line))
    for f in range(FUNCTIONS):
        label = text(name(f))
        body += message(
            5, number(1, f + 1) + number(2, label) + number(3, label) + number(4, text(file(f)))
        )
    for value in strings:
        body += message(6, value.encode())
    out.write(bytes(body))


WRITERS = {
    "folded": ("folded.txt", write_folded, 60_000),
    "perf": ("perf.txt", write_perf, 40_000),
    "sample": ("sample.txt", write_sample, 400_000),
    "chrome": ("chrome.json", write_chrome, 20_000),
    "cpuprofile": ("v8.cpuprofile", write_cpuprofile, 2_000_000),
    "firefox": ("firefox.json", write_firefox, 2_000_000),
    "speedscope": ("speedscope.json", write_speedscope, 300_000),
    "instruments": ("instruments.xml", write_instruments, 200_000),
    "pprof": ("pprof.pb", write_pprof, 400_000),
}


def generate(kind, directory, count, compress, shallow=False, shuffle=False):
    """Write one recording, and say where it is and how large."""
    target, write, default = WRITERS[kind]
    path = directory / target
    tree = Tree(shallow)
    samples = tree.samples(count or default)
    if shuffle:
        random.Random(271).shuffle(samples)
    mode = {"mode": "wb"} if kind == "pprof" else {"mode": "w", "encoding": "utf-8"}
    with open(path, **mode) as out:
        write(tree, samples, out)
    if compress:
        with gzip.GzipFile(f"{path}.gz", "wb", 6, mtime=0) as out:
            out.write(path.read_bytes())
    return f"{path}\t{path.stat().st_size / 2**20:.1f} MiB"


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("dir", type=Path)
    parser.add_argument("formats", nargs="*", help=" ".join(WRITERS))
    parser.add_argument("--samples", type=int, help="samples in each recording")
    parser.add_argument("--gzip", action="store_true", help="also write FILE.gz")
    parser.add_argument("--shuffle", action="store_true", help="no runs of equal stacks")
    parser.add_argument("--shallow", action="store_true", help="stacks of at most two frames")
    parser.add_argument("--jobs", type=int, default=4, help="formats written at once")
    args = parser.parse_args()
    if unknown := set(args.formats) - set(WRITERS):
        parser.error(f"unknown format: {' '.join(sorted(unknown))}")
    args.dir.mkdir(parents=True, exist_ok=True)
    with ProcessPoolExecutor(args.jobs) as pool:
        jobs = [
            pool.submit(generate, kind, args.dir, args.samples, args.gzip, args.shallow, args.shuffle)
            for kind in args.formats or WRITERS
        ]
        for job in as_completed(jobs):
            print(job.result(), file=sys.stderr)


if __name__ == "__main__":
    main()
