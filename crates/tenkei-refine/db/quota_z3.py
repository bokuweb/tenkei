# /// script
# requires-python = ">=3.12,<3.13"
# dependencies = ["pgserver==0.1.4", "psycopg[binary]==3.3.10", "z3-solver==4.15.4.0"]
# ///
"""Generate minimal stale quota updates and replay them against PostgreSQL."""

import json
import tempfile
from contextlib import ExitStack
from dataclasses import asdict, dataclass, replace

import pgserver
import psycopg
import z3

from quota import Quota, read, retry, setup_quota, write


@dataclass(frozen=True)
class Witness:
    used: int
    capacity: int
    lowered: int
    raised: int


def witnesses():
    variables = z3.Ints("used capacity lowered raised")
    used, capacity, lowered, raised = variables
    legal = [
        0 <= used,
        used <= lowered,
        lowered < capacity,
        used < raised,
        raised <= capacity,
        capacity <= 2**31 - 1,
    ]
    capacity_first = z3.Bool("capacity_first")
    first_used = z3.If(capacity_first, used, raised)
    first_capacity = z3.If(capacity_first, lowered, capacity)
    accept = raised <= lowered
    final_used = z3.If(accept, raised, first_used)
    final_capacity = z3.If(accept, lowered, first_capacity)
    solver = z3.Solver()
    solver.add(*legal, z3.Or(final_used < 0, final_used > final_capacity))
    result = solver.check()
    if result != z3.unsat:
        raise RuntimeError(f"unexpected revalidation result: {result}")
    print(json.dumps({"revalidation_violation": str(result)}), flush=True)

    for case, goal in (
        ("violation", raised > lowered),
        ("boundary", raised == lowered),
    ):
        optimizer = z3.Optimize()
        optimizer.add(*legal, goal)
        for var in variables:
            optimizer.minimize(var)
        result = optimizer.check()
        if result != z3.sat:
            raise RuntimeError(f"{case}: {result}")
        model = optimizer.model()
        yield case, Witness(*(model[var].as_long() for var in variables))


def replay(a, b, observer, case, inputs, order, mode):
    initial = Quota(inputs.used, inputs.capacity, 1, 1)
    name = f"{case}_{order[0]}_{mode}"
    setup_quota(a, b, observer, name, initial=initial, constraint=mode == "check_only")
    left, right = read(a), read(b)
    if left != initial or right != initial:
        raise AssertionError((left, right, initial))

    def check(step, result, outcome, state):
        event = {
            "case": case,
            "inputs": asdict(inputs),
            "order": order,
            "mode": mode,
            "step": step,
            "actual": [result, asdict(read(observer))],
            "expected": [outcome, asdict(state)],
        }
        print(json.dumps(event), flush=True)
        if event["actual"] != event["expected"]:
            raise AssertionError(event)

    values = {"capacity": inputs.lowered, "used": inputs.raised}
    first, second = order
    intermediate = replace(initial, version=2, **{first: values[first]})
    merged = Quota(inputs.raised, inputs.lowered, 3, 1)
    guarded = mode == "guarded"
    check(
        "first",
        write(a, left, first, values[first], guard=guarded),
        "updated",
        intermediate,
    )
    result = write(b, right, second, values[second], guard=guarded)
    if guarded:
        check("stale", result, "conflict", intermediate)
        result = retry(b, right, second, values[second])
        if case == "violation":
            check("retry", result, "invalid", intermediate)
        else:
            check("retry", result, "updated", merged)
    elif mode == "check_only" and case == "violation":
        check("stale", result, "23514", intermediate)
    else:
        check("stale", result, "updated", merged)


def main():
    cases = list(witnesses())
    with (
        pgserver.get_server(tempfile.mkdtemp(), cleanup_mode="delete") as server,
        ExitStack() as stack,
    ):
        connections = [
            stack.enter_context(psycopg.connect(server.get_uri(), autocommit=True))
            for _ in range(3)
        ]
        for case, inputs in cases:
            for order in (("capacity", "used"), ("used", "capacity")):
                for mode in ("unguarded", "check_only", "guarded"):
                    replay(*connections, case, inputs, order, mode)


if __name__ == "__main__":
    main()
