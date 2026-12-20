"""Leaf weights of the samples inside the long `paint` intervals.

An independent reading of two `xctrace export` documents in one file
(the time profile, then the signposts), with the XML parser of the
Python standard library, to compare the decoder and the windows of a
selection with:

    gunzip -c frames.xml.gz | python3 during.py > frames.during.txt

Lines: `window START END` for each paint of at least 4 ms, on the
clock of the trace in nanoseconds, then `WEIGHT NAME` per leaf function
of the samples whose time lies in one of them.
"""

import collections
import sys
import xml.etree.ElementTree as ET


def resolver():
    ids = {}

    def resolve(element):
        """Register every id below an element, and follow a ref."""
        for child in element:
            resolve(child)
        if "ref" in element.attrib:
            return ids[element.attrib["ref"]]
        if "id" in element.attrib:
            ids[element.attrib["id"]] = element
        return element

    return resolve


# each export is a document of its own, with ids of its own.
text = sys.stdin.read()
end = "</trace-query-result>"
documents = [
    "<trace-query-result>" + part[: part.index(end) + len(end)]
    for part in text.split("<trace-query-result>")[1:]
]
samples, signposts = [], set()
for document in documents:
    resolve = resolver()
    for row in ET.fromstring(document).iter("row"):
        fields = {child.tag: resolve(child) for child in row}
        if "sample-time" in fields:
            stack = fields.get("tagged-backtrace")
            leaf = resolve(stack[0]).attrib["name"] if stack is not None and len(stack) else "[no stack]"
            samples.append((int(fields["sample-time"].text), int(fields["weight"].text), leaf))
        elif "event-time" in fields:
            # a set: the second table of the export repeats the first.
            signposts.add(
                (
                    int(fields["event-time"].text),
                    fields["event-type"].text,
                    fields["os-signpost-identifier"].text,
                    fields["signpost-name"].text,
                )
            )

begun, windows = {}, []
for time, kind, ident, name in sorted(signposts):
    if name != "paint":
        continue
    if kind == "Begin":
        begun[ident] = time
    elif kind == "End" and time - begun[ident] >= 4_000_000:
        windows.append((begun.pop(ident), time))

own = collections.Counter()
for time, weight, leaf in samples:
    if any(start <= time < end for start, end in windows):
        own[leaf] += weight

for start, end in windows:
    print("window", start, end, sep="\t")
for name, weight in sorted(own.items(), key=lambda item: (-item[1], item[0])):
    print(weight, name, sep="\t")
