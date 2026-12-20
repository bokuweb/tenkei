import json
import sqlite3
import sys
from contextlib import ExitStack, closing
from dataclasses import asdict
from pathlib import Path
from tempfile import TemporaryDirectory

from db_replay import InvariantViolation, verify_schedule

STEPS = {
    "A.read": "A.read",
    "A.commit": "A.edit",
    "B.read": "B.delete",
    "B.commit": "B.create",
}
ABA = ["A.read", "B.delete", "B.create", "A.edit"]


def document_rule():
    state = (1, 0, "original")
    seen = None

    def matches(event):
        nonlocal state, seen
        outcome = None
        if event.step == "A.read":
            seen = outcome = state
        elif event.step == "A.edit":
            outcome = int(seen is not None and seen == state)
            if outcome:
                state = (seen[0], 1, "edited")
        elif event.step == "B.delete":
            outcome, state = 1, None
        elif event.step == "B.create":
            outcome, state = 1, (2, 0, "new")
        return (event.outcome, event.state) == (outcome, state)

    return matches


def replay(order, *, guarded):
    with TemporaryDirectory() as directory, ExitStack() as stack:

        def connect():
            return stack.enter_context(
                closing(
                    sqlite3.connect(Path(directory) / "docs.db", isolation_level=None)
                )
            )

        editor, owner, observer = connect(), connect(), connect()
        owner.execute(
            "CREATE TABLE docs (name TEXT PRIMARY KEY, generation INTEGER, "
            "revision INTEGER, body TEXT)"
        )
        owner.execute("INSERT INTO docs VALUES ('draft', 1, 0, 'original')")
        query = "SELECT generation, revision, body FROM docs WHERE name = 'draft'"
        snapshot = None

        def read():
            nonlocal snapshot
            snapshot = editor.execute(query).fetchone()
            return snapshot

        def edit():
            if snapshot is None:
                return 0
            generation, revision, _ = snapshot
            sql = (
                "UPDATE docs SET body = 'edited', revision = revision + 1 "
                "WHERE name = 'draft' AND revision = ?"
            )
            if guarded:
                return editor.execute(
                    sql + " AND generation = ?", (revision, generation)
                ).rowcount
            return editor.execute(sql, (revision,)).rowcount

        operations = {
            "A.read": read,
            "A.edit": edit,
            "B.delete": lambda: (
                owner.execute("DELETE FROM docs WHERE name = 'draft'").rowcount
            ),
            "B.create": lambda: (
                owner.execute("INSERT INTO docs VALUES ('draft', 2, 0, 'new')").rowcount
            ),
        }
        return verify_schedule(
            order,
            operations,
            read=lambda: observer.execute(query).fetchone(),
            invariant=document_rule(),
        )


def check(orders):
    schedules = [[STEPS[step] for step in order] for order in orders]
    if len(schedules) != 6 or len(set(map(tuple, schedules))) != 6:
        raise ValueError("Expected six distinct schedules")
    for order in schedules:
        if sorted(order) != sorted(STEPS.values()) or (
            order.index("A.read") > order.index("A.edit")
            or order.index("B.delete") > order.index("B.create")
        ):
            raise ValueError(f"Expected FIFO steps: {order}")
        for guarded in (True, False):
            try:
                trace = replay(order, guarded=guarded)
                violation = False
            except InvariantViolation as failure:
                trace = failure.trace
                violation = True
                last = trace[-1]
                if (last.step, last.outcome, last.state) != (
                    "A.edit",
                    1,
                    (2, 1, "edited"),
                ):
                    raise
            print(
                json.dumps(
                    {
                        "order": order,
                        "guarded": guarded,
                        "violation": violation,
                        "trace": [asdict(event) for event in trace],
                    }
                )
            )
            if violation != (order == ABA and not guarded) or len(trace) != 5:
                raise RuntimeError(f"Unexpected result for {order}: {trace}")


if __name__ == "__main__":
    check(json.load(sys.stdin))
