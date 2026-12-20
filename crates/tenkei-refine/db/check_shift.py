import argparse
import json
import sys
from dataclasses import asdict
from itertools import permutations

import http_shift
from db_replay import InvariantViolation

STEPS = ("A.read", "A.commit", "B.read", "B.commit")
ORDERS = {
    order
    for order in permutations(STEPS)
    if order.index("A.read") < order.index("A.commit")
    and order.index("B.read") < order.index("B.commit")
}


def expected(order, guarded, *, http):
    roster = ["A", "B"]
    eligible = set()
    trace = [{"step": None, "outcome": None, "state": roster}]
    for step in order:
        doctor, operation = step.split(".")
        if operation == "read":
            allowed = len(roster) == 2
            if allowed:
                eligible.add(doctor)
            outcome = {"status": 200, "allowed": allowed} if http else allowed
        else:
            left = doctor in eligible and (not guarded or len(roster) > 1)
            if left:
                roster = [name for name in roster if name != doctor]
            outcome = (
                {"status": 200 if left else 409, "left": left} if http else int(left)
            )
        trace.append({"step": step, "outcome": outcome, "state": roster})
    return trace


def compare(trace, reference):
    for index, (actual, wanted) in enumerate(zip(trace, reference, strict=True)):
        if json.dumps(actual, sort_keys=True) != json.dumps(wanted, sort_keys=True):
            raise ValueError(f"Step {index} expected {wanted}, observed {actual}")


def check(rows, output, *, replay):
    seen = set()
    for row in rows:
        order = tuple(row["order"])
        guarded = row["guarded"]
        key = (order, guarded)
        if order not in ORDERS or type(guarded) is not bool or key in seen:
            raise ValueError(f"Invalid or duplicate schedule {key}")
        seen.add(key)
        if not replay:
            compare(row["trace"], expected(order, guarded, http=False))
        try:
            trace = http_shift.replay(order, guarded=guarded)
            violation = False
        except InvariantViolation as failure:
            trace = failure.trace
            violation = True
        events = [asdict(event) for event in trace]
        result = {
            "order": order,
            "guarded": guarded,
            "trace": events,
            "violation": violation,
        }
        print(json.dumps(result), file=output, flush=True)
        if replay:
            compare(events, row["trace"])
        compare(events, expected(order, guarded, http=True))
        if violation is not row["violation"] or violation != (not trace[-1].state):
            raise ValueError(f"Unexpected HTTP violation for {key}")
    if not seen or (not replay and len(seen) != 2 * len(ORDERS)):
        raise ValueError("Missing shift schedules")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--replay",
        action="store_true",
        help="Read saved HTTP traces instead of the full SQLite run",
    )
    args = parser.parse_args()
    check(map(json.loads, sys.stdin), sys.stdout, replay=args.replay)
