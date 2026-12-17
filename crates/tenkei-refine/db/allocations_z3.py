# /// script
# requires-python = ">=3.12,<3.13"
# dependencies = ["pgserver==0.1.4", "psycopg[binary]==3.3.10", "z3-solver==4.15.4.0"]
# ///

import argparse
import json
import tempfile
from contextlib import ExitStack
from dataclasses import asdict, dataclass
from pathlib import Path

import pgserver
import psycopg
import z3

from quota_z3 import load_orders

INT_MAX = 2**31 - 1
BEGIN = {
    "repeatable_read": "BEGIN ISOLATION LEVEL REPEATABLE READ",
    "serializable": "BEGIN ISOLATION LEVEL SERIALIZABLE",
}


@dataclass(frozen=True)
class Witness:
    capacity: int
    a: int
    b: int


def witnesses():
    variables = z3.Ints("capacity a b")
    capacity, a, b = variables
    first = z3.If(a <= capacity, a, 0)
    final = z3.If(first + b <= capacity, first + b, first)
    solver = z3.Solver()
    solver.add(capacity > 0, a > 0, b > 0, final > capacity)
    result = solver.check()
    if result != z3.unsat:
        raise RuntimeError(f"unexpected serialized violation result: {result}")
    print(json.dumps({"serialized_violation": str(result)}), flush=True)

    for case, goal in (
        ("violation", a + b > capacity),
        ("boundary", a + b == capacity),
        ("wide", z3.And(capacity == INT_MAX, a + b > capacity)),
    ):
        optimizer = z3.Optimize()
        optimizer.add(0 < a, a < b, b <= capacity, capacity <= INT_MAX, goal)
        for variable in variables:
            optimizer.minimize(variable)
        result = optimizer.check()
        if result != z3.sat:
            raise RuntimeError(f"{case}: {result}")
        model = optimizer.model()
        yield case, Witness(*(model[v].as_long() for v in variables))


def begin(conn, mode):
    conn.execute(BEGIN[mode])
    return conn.execute("SELECT coalesce(sum(units), 0) FROM allocations").fetchone()[0]


def commit(conn, actor, total, units, capacity):
    try:
        accepted = total + units <= capacity
        if accepted:
            conn.execute("INSERT INTO receipts VALUES (%s)", (actor,))
            conn.execute("INSERT INTO allocations VALUES (%s, %s)", (actor, units))
        conn.execute("COMMIT")
        return "accepted" if accepted else "rejected"
    except psycopg.errors.SerializationFailure:
        conn.execute("ROLLBACK")
        return "40001"


def observe(conn):
    return {
        "allocations": dict(
            conn.execute("SELECT actor, units FROM allocations ORDER BY actor")
        ),
        "receipts": [
            actor
            for (actor,) in conn.execute("SELECT actor FROM receipts ORDER BY actor")
        ],
    }


def replay(clients, observer, case, inputs, index, order, mode):
    observer.execute("TRUNCATE allocations, receipts")
    amounts = {"A": inputs.a, "B": inputs.b}
    snapshots = {}
    expected = {}

    def check(step, result, outcome):
        event = {
            "case": case,
            "inputs": asdict(inputs),
            "index": index,
            "order": order,
            "mode": mode,
            "step": step,
            "actual": [result, observe(observer)],
            "expected": [
                outcome,
                {"allocations": expected, "receipts": sorted(expected)},
            ],
        }
        print(json.dumps(event), flush=True)
        if event["actual"] != event["expected"]:
            raise AssertionError(event)

    overlap = order[1].endswith(".read")
    for label in order:
        actor, step = label.split(".")
        conn = clients[actor]
        if step == "read":
            snapshots[actor] = begin(conn, mode)
            check(label, snapshots[actor], sum(expected.values()))
            continue

        units = amounts[actor]
        result = commit(conn, actor, snapshots[actor], units, inputs.capacity)
        if expected and overlap and mode == "serializable":
            check(label, result, "40001")
            result = commit(conn, actor, begin(conn, mode), units, inputs.capacity)
            label = actor + ".retry"

        if (
            not expected
            or case == "boundary"
            or (overlap and mode == "repeatable_read")
        ):
            expected[actor] = units
            outcome = "accepted"
        else:
            outcome = "rejected"
        check(label, result, outcome)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--orders", type=Path, required=True)
    parser.add_argument("--index", type=int, choices=range(6))
    parser.add_argument("--case", choices=("violation", "boundary", "wide"))
    parser.add_argument("--mode", choices=BEGIN)
    args = parser.parse_args()
    orders = load_orders(args.orders)
    cases = dict(witnesses())
    with (
        pgserver.get_server(tempfile.mkdtemp(), cleanup_mode="delete") as server,
        ExitStack() as stack,
    ):
        observer, a, b = [
            stack.enter_context(psycopg.connect(server.get_uri(), autocommit=True))
            for _ in range(3)
        ]
        observer.execute("CREATE TABLE receipts (actor text PRIMARY KEY)")
        observer.execute(
            "CREATE TABLE allocations (actor text PRIMARY KEY, units int NOT NULL CHECK (units > 0))"
        )
        for case in [args.case] if args.case else cases:
            for index, order in enumerate(orders):
                if args.index is not None and args.index != index:
                    continue
                for mode in [args.mode] if args.mode else BEGIN:
                    replay(
                        {"A": a, "B": b},
                        observer,
                        case,
                        cases[case],
                        index,
                        order,
                        mode,
                    )


if __name__ == "__main__":
    main()
