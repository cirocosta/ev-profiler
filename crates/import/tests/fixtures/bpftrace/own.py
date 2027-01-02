"""Own weight of every function in each map of a bpftrace text output.

python3 own.py workload.txt > workload.own.txt
"""

import collections
import re
import sys

own = collections.Counter()
entry = re.compile(r"^(@\w*)\[(.*?)\]: (\d+)$", re.M | re.S)
for name, key, value in entry.findall(open(sys.argv[1]).read()):
    # a run of indented lines is a stack, innermost function first.
    stacks = [s.split() for s in re.findall(r"(?:^ {8}\S.*\n)+", key, re.M)]
    if not stacks:
        continue
    # a complete stack of the arm64 kernel ends where it was entered.
    stacks.sort(key=lambda s: not s[-1].startswith("el0t_64_sync"))
    own[name, stacks[0][0].split("+")[0]] += int(value)
for (name, function), weight in sorted(own.items()):
    print(name, function, weight)
