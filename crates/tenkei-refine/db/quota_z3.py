# /// script
# requires-python = ">=3.12,<3.13"
# dependencies = ["pgserver==0.1.4", "psycopg[binary]==3.3.10", "z3-solver==4.15.4.0"]
# ///
"""Generate minimal stale quota updates and replay them against PostgreSQL."""

import argparse
import json
import tempfile
from contextlib import ExitStack
from dataclasses import asdict, dataclass, replace
from itertools import permutations
from pathlib import Path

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


def load_orders(path):
    orders = json.loads(path.read_text())
    legal = [
        list(order)
        for order in permutations(["A.read", "A.commit", "B.read", "B.commit"])
        if all(
            order.index(f"{actor}.read") < order.index(f"{actor}.commit")
            for actor in "AB"
        )
    ]
    if (
        not isinstance(orders, list)
        or len(orders) != len(legal)
        or any(order not in orders for order in legal)
    ):
        raise ValueError("expected all six distinct FIFO orders")
    return orders


def replay(a, b, observer, case, inputs, index, order, mode):
    initial = Quota(inputs.used, inputs.capacity, 1, 1)
    name = f"{case}_{index}_{mode}"
    setup_quota(a, b, observer, name, initial=initial, constraint=mode == "check_only")

    def check(step, result, outcome, state):
        event = {
            "case": case,
            "inputs": asdict(inputs),
            "index": index,
            "order": order,
            "mode": mode,
            "step": step,
            "actual": [result, asdict(read(observer))],
            "expected": [outcome, asdict(state)],
        }
        print(json.dumps(event), flush=True)
        if event["actual"] != event["expected"]:
            raise AssertionError(event)

    clients = {"A": (a, "capacity", inputs.lowered), "B": (b, "used", inputs.raised)}
    snapshots = {}
    guarded = mode == "guarded"
    overlap = order[1].endswith(".read")
    expected = initial
    merged = Quota(inputs.raised, inputs.lowered, 3, 1)
    for label in order:
        actor, step = label.split(".")
        conn, field, value = clients[actor]
        if step == "read":
            snapshots[actor] = read(conn)
            check(label, asdict(snapshots[actor]), asdict(expected), expected)
            continue

        snapshot = snapshots[actor]
        candidate = replace(snapshot, **{field: value})
        result = "invalid"
        if 0 <= candidate.used <= candidate.capacity:
            result = write(conn, snapshot, field, value, guard=guarded)

        if expected == initial:
            expected = (
                replace(initial, capacity=inputs.lowered, version=2)
                if actor == "A"
                else replace(initial, used=inputs.raised, version=2)
            )
            check(label, result, "updated", expected)
        elif overlap and guarded:
            check(label, result, "conflict", expected)
            retried = retry(conn, snapshot, field, value)
            if case == "violation":
                check(actor + ".retry", retried, "invalid", expected)
            else:
                check(actor + ".retry", retried, "updated", merged)
        elif case == "violation" and not overlap:
            check(label, result, "invalid", expected)
        elif case == "violation" and mode == "check_only":
            check(label, result, "23514", expected)
        else:
            check(label, result, "updated", merged)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--orders", type=Path, required=True)
    parser.add_argument("--index", type=int, choices=range(6))
    parser.add_argument("--case", choices=("violation", "boundary"))
    modes = ("unguarded", "check_only", "guarded")
    parser.add_argument("--mode", choices=modes)
    args = parser.parse_args()
    orders = load_orders(args.orders)
    cases = dict(witnesses())
    with (
        pgserver.get_server(tempfile.mkdtemp(), cleanup_mode="delete") as server,
        ExitStack() as stack,
    ):
        connections = [
            stack.enter_context(psycopg.connect(server.get_uri(), autocommit=True))
            for _ in range(3)
        ]
        for case in [args.case] if args.case else cases:
            for index, order in enumerate(orders):
                if args.index is not None and args.index != index:
                    continue
                for mode in [args.mode] if args.mode else modes:
                    replay(*connections, case, cases[case], index, order, mode)


if __name__ == "__main__":
    main()
