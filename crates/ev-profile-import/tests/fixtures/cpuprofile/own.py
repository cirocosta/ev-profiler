"""Samples per leaf function of a V8 `.cpuprofile`.

An independent reading of the profile, with the JSON parser of the
Python standard library, to compare the decoder with:

    python3 own.py < workload.cpuprofile > workload.own.txt
"""

import collections
import json
import sys

profile = json.load(sys.stdin)
names = {
    node["id"]: node["callFrame"]["functionName"] or "(anonymous)"
    for node in profile["nodes"]
}
own = collections.Counter(names[sample] for sample in profile["samples"])
for name, samples in sorted(own.items(), key=lambda item: (-item[1], item[0])):
    print(samples, name, sep="\t")
