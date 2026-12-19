"""Run Tenkei's two-writer schedules against a disposable on-call roster."""

import json
import sqlite3
import sys
from contextlib import ExitStack, closing, contextmanager
from dataclasses import asdict
from pathlib import Path
from tempfile import TemporaryDirectory

from db_replay import InvariantViolation, verify_schedule


@contextmanager
def shift(*, guarded):
    with TemporaryDirectory() as directory, ExitStack() as stack:

        def connect():
            return stack.enter_context(
                closing(
                    sqlite3.connect(Path(directory) / "shift.db", isolation_level=None)
                )
            )

        observer = connect()
        observer.execute("CREATE TABLE roster (doctor TEXT PRIMARY KEY)")
        observer.execute("INSERT INTO roster VALUES ('A'), ('B')")

        def register(doctor):
            db = connect()
            allowed = None

            def read():
                nonlocal allowed
                allowed = db.execute("SELECT COUNT(*) FROM roster").fetchone()[0] > 1
                return allowed

            def commit():
                if allowed is None:
                    raise ValueError("Missing eligibility check")
                if not allowed:
                    return 0
                sql = "DELETE FROM roster WHERE doctor = ?"
                if guarded:
                    sql += " AND (SELECT COUNT(*) FROM roster) > 1"
                return db.execute(sql, (doctor,)).rowcount

            return {f"{doctor}.read": read, f"{doctor}.commit": commit}

        def roster():
            return [
                r[0]
                for r in observer.execute("SELECT doctor FROM roster ORDER BY doctor")
            ]

        yield {**register("A"), **register("B")}, roster


def replay(order, *, guarded):
    with shift(guarded=guarded) as (operations, roster):
        return verify_schedule(
            order, operations, read=roster, invariant=lambda event: bool(event.state)
        )


def check(orders):
    if len(orders) != 6 or len(set(map(tuple, orders))) != 6:
        raise ValueError("Expected all six distinct FIFO schedules")
    for order in orders:
        if sorted(order) != ["A.commit", "A.read", "B.commit", "B.read"]:
            raise ValueError("Expected a read and commit per doctor")
        for guarded in (False, True):
            try:
                trace = replay(order, guarded=guarded)
                violated = False
            except InvariantViolation as failure:
                trace = failure.trace
                violated = True
            print(
                json.dumps(
                    {
                        "order": order,
                        "guarded": guarded,
                        "violation": violated,
                        "trace": [asdict(event) for event in trace],
                    }
                )
            )
            stale = order[1].endswith(".read")
            if violated != (stale and not guarded) or len(trace) != 5:
                raise RuntimeError("Unexpected roster violation or missing step")
            if not violated and len(trace[-1].state) != 1:
                raise RuntimeError("Expected one successful departure")


if __name__ == "__main__":
    check(json.load(sys.stdin))
