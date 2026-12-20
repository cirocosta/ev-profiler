"""The time of its own that each name has in a Chrome trace, in
nanoseconds: the length of its spans less the spans inside them.

It reads the trace with the JSON parser of the standard library and
shares no code with the decoder, which is the point: the test compares
the two.

    python3 own.py node.trace.json > node.own.txt
"""

import collections
import json
import sys


def spans(events):
    """Complete (X) events, and begin (B) and end (E) pairs, per thread."""
    threads = collections.defaultdict(list)
    open_ = collections.defaultdict(list)
    for order, event in enumerate(events):
        thread = (event["pid"], event["tid"])
        if event["ph"] == "X":
            start = event["ts"]
            threads[thread].append((start, start + event["dur"], order, event["name"]))
        elif event["ph"] == "B":
            open_[thread].append((event["ts"], order, event["name"]))
        elif event["ph"] == "E":
            start, began, name = open_[thread].pop()
            threads[thread].append((start, event["ts"], began, name))
    assert not any(open_.values()), "a begin without an end"
    return threads


def own(threads):
    total = collections.Counter()
    for found in threads.values():
        # the outer of two that start together first.
        found.sort(key=lambda span: (span[0], -span[1], span[2]))
        stack = []
        for start, end, _, name in found:
            if start == end:
                continue
            while stack and stack[-1][0] <= start:
                stack.pop()
            if stack:
                assert end <= stack[-1][0], "spans that cross"
                total[stack[-1][1]] -= end - start
            total[name] += end - start
            stack.append((end, name))
    return total


def main(path):
    with open(path, encoding="utf-8") as file:
        events = json.load(file)["traceEvents"]
    for name, micros in sorted(own(spans(events)).items()):
        if micros:
            print(f"{micros * 1000}\t{name}")


main(sys.argv[1])
