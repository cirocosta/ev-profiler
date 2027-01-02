"""Compare catalog rows with the native go tool trace parsed event stream."""
import argparse
import json
from pathlib import Path
import re
import subprocess

STATES = {
    "Undetermined": "undetermined", "NotExist": "not-exist",
    "Runnable": "runnable", "Running": "running",
    "Waiting": "waiting", "Syscall": "syscall",
}
EDGE = re.compile(
    r"M=-?\d+ P=-?\d+ G=(-?\d+) StateTransition Time=(-?\d+)"
    r" GoID=(\d+) (\w+)->(\w+) Reason="
)


def expected_rows(go, trace, functions):
    with subprocess.Popen(
        [go, "tool", "trace", "-d=parsed", str(trace)],
        stdout=subprocess.PIPE, text=True
    ) as proc:
        selected = None
        stack_field = None
        for line in proc.stdout:
            if line.startswith("M="):
                if selected is not None:
                    yield selected
                selected = stack_field = None
                match = EDGE.match(line)
                if not match:
                    continue
                actor, time, target, before, after = match.groups()
                if before == after:
                    continue
                if before == "Undetermined":
                    kind = "observed"
                elif before == "NotExist":
                    kind = "create"
                elif after == "NotExist":
                    kind = "destroy"
                else:
                    continue
                selected = dict(
                    kind=kind, trace_time_ns=time, goroutine_id=target,
                    context_goroutine_id=actor, **{
                        "from": STATES[before], "to": STATES[after],
                    })
            elif selected is not None and functions:
                if line == "TransitionStack=\n":
                    stack_field = "target_top_function"
                elif line == "Stack=\n" and selected["kind"] == "create":
                    stack_field = "context_top_function"
                elif stack_field is not None:
                    # Native debug output lists the first frame after the
                    # stack heading. Do not substitute a caller if unnamed.
                    if line.startswith("\t") and " @ " in line:
                        name = line.strip().rsplit(" @ ", 1)[0]
                        if name:
                            selected[stack_field] = name
                    stack_field = None
        if selected is not None:
            yield selected
        if proc.wait() != 0:
            raise RuntimeError("native go tool trace failed")


def main():
    if not __debug__:
        raise SystemExit("run verifier without Python optimization")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    parser.add_argument("catalog", type=Path)
    parser.add_argument("--go", default="go")
    parser.add_argument("--functions", action="store_true")
    args = parser.parse_args()
    got = json.loads(args.catalog.read_text())
    assert got["schema"] == 1
    expected = list(expected_rows(args.go, args.trace, args.functions))
    assert len(got["edges"]) == len(expected), (len(got["edges"]), len(expected))
    for idx, (native, actual) in enumerate(zip(expected, got["edges"])):
        assert native == actual, (idx, native, actual)
    counts = {kind: sum(e["kind"] == kind for e in expected)
              for kind in ("observed", "create", "destroy")}
    print(f"{args.trace.name}: {len(expected)} exact native rows {counts}")


if __name__ == "__main__":
    main()
