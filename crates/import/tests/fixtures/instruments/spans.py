"""The frame log that `frames.c` writes, as a Chrome trace of spans.

The log is on the uptime clock of the machine, in nanoseconds:

    python3 spans.py < frames.log > frames.spans.json
"""

import sys


def us(ns):
    """Nanoseconds as microseconds with three decimals, exactly."""
    return f"{ns // 1000}.{ns % 1000:03d}"


lines = sys.stdin.read().splitlines()
head = lines[0].split()
pid, tid = int(head[1]), int(head[3])
events = [
    f'{{"ph":"M","pid":{pid},"tid":{tid},"name":"thread_name","args":{{"name":"UI thread"}}}}',
    f'{{"ph":"M","pid":{pid},"name":"process_name","args":{{"name":"frames"}}}}',
]
for line in lines[1:]:
    fields = line.split()
    serial = int(fields[1])
    build, built, paint, painted = (int(fields[i]) for i in (3, 4, 6, 7))
    for name, start, end in (("frame", build, painted), ("build", build, built), ("paint", paint, painted)):
        events.append(
            f'{{"ph":"X","pid":{pid},"tid":{tid},"name":"{name}",'
            f'"ts":{us(start)},"dur":{us(end - start)},"args":{{"serial":{serial}}}}}'
        )
print('{"traceEvents":[')
print(",\n".join(events))
print("]}")
