# /// script
# requires-python = ">=3.12,<3.13"
# dependencies = ["pgserver==0.1.4", "psycopg[binary]==3.3.10"]
# ///
"""Replay stale partial updates against a disposable PostgreSQL database."""

import json
import tempfile
from contextlib import ExitStack
from dataclasses import asdict, dataclass, replace

import pgserver
import psycopg
from psycopg import errors, sql
from psycopg.rows import class_row


@dataclass(frozen=True)
class Quota:
    used: int
    capacity: int
    version: int
    generation: int


INITIAL = Quota(4, 10, 1, 1)


def read(conn):
    with conn.cursor(row_factory=class_row(Quota)) as cursor:
        return cursor.execute(
            "SELECT used, capacity, version, generation FROM quota WHERE id = 1"
        ).fetchone()


def write(conn, snapshot, field, value, *, guard=True):
    if field not in ("used", "capacity"):
        raise ValueError(field)
    statement = sql.SQL(
        "UPDATE quota SET {} = %s, version = version + 1 WHERE id = 1"
    ).format(sql.Identifier(field))
    params = [value]
    if guard:
        statement += sql.SQL(" AND generation = %s AND version = %s")
        params.extend([snapshot.generation, snapshot.version])
    try:
        changed = conn.execute(statement, params).rowcount
    except (errors.CheckViolation, errors.NotNullViolation) as error:
        return error.sqlstate
    return "updated" if changed == 1 else "conflict"


def retry(conn, original, field, value):
    latest = read(conn)
    if latest is None or latest.generation != original.generation:
        return "gone"
    candidate = replace(latest, **{field: value})
    if not 0 <= candidate.used <= candidate.capacity:
        return "invalid"
    return write(conn, latest, field, value)


def setup_quota(a, b, observer, name, *, constraint=True, initial: Quota = INITIAL):
    schema = sql.Identifier(name)
    observer.execute(sql.SQL("CREATE SCHEMA {}").format(schema))
    for conn in (a, b, observer):
        conn.execute(sql.SQL("SET search_path TO {}").format(schema))
    observer.execute(
        """CREATE TABLE quota (
            id int PRIMARY KEY, used int NOT NULL, capacity int NOT NULL,
            version bigint NOT NULL, generation bigint NOT NULL
        )"""
    )
    if constraint:
        observer.execute("ALTER TABLE quota ADD CHECK (used >= 0 AND used <= capacity)")
    observer.execute(
        "INSERT INTO quota VALUES (1, %s, %s, %s, %s)",
        (initial.used, initial.capacity, initial.version, initial.generation),
    )


def replay(a, b, observer, name, *, constraint=True):
    setup_quota(a, b, observer, name, constraint=constraint)
    left, right = read(a), read(b)
    if left != INITIAL or right != INITIAL:
        raise AssertionError((left, right))

    def check(action, result, expected, state):
        actual = read(observer)
        event = {
            "case": name,
            "action": action,
            "result": result,
            "expected": expected,
            "state": asdict(actual) if actual else None,
            "expected_state": asdict(state) if state else None,
        }
        print(json.dumps(event), flush=True)
        if (result, actual) != (expected, state):
            raise AssertionError(event)

    check("A and B read version 1", "read", "read", INITIAL)
    lowered = Quota(4, 5, 2, 1)
    raised = Quota(8, 10, 2, 1)
    broken = Quota(8, 5, 3, 1)
    if name == "partial":
        for field, value, code in [
            ("capacity", 3, "23514"),
            ("used", -1, "23514"),
            ("capacity", None, "23502"),
        ]:
            check(f"A {field}={value}", write(a, left, field, value), code, INITIAL)
        check(
            "A capacity=4", write(a, left, "capacity", 4), "updated", Quota(4, 4, 2, 1)
        )
    elif name == "recreate":
        a.execute("DELETE FROM quota WHERE id=1")
        check("B used=8 after delete", write(b, right, "used", 8), "conflict", None)
        a.execute("INSERT INTO quota VALUES (1, 4, 10, 1, 2)")
        fresh = Quota(4, 10, 1, 2)
        check("B used=8 after recreate", write(b, right, "used", 8), "conflict", fresh)
        check("B retry", retry(b, right, "used", 8), "gone", fresh)
    elif name == "reverse":
        check("B used=8", write(b, right, "used", 8), "updated", raised)
        check("A capacity=5", write(a, left, "capacity", 5), "conflict", raised)
        check("A retry", retry(a, left, "capacity", 5), "invalid", raised)
    else:
        check("A capacity=5", write(a, left, "capacity", 5), "updated", lowered)
        if name in ("unguarded", "check_only"):
            result = write(b, right, "used", 8, guard=False)
            check(
                "B used=8",
                result,
                "23514" if constraint else "updated",
                lowered if constraint else broken,
            )
            return
        value = 5 if name == "compatible" else 8
        check(f"B used={value}", write(b, right, "used", value), "conflict", lowered)
        if name == "blind_retry":
            check(
                "B refreshes version only",
                write(b, read(b), "used", 8),
                "updated",
                broken,
            )
        elif name == "compatible":
            check(
                "B retry", retry(b, right, "used", value), "updated", Quota(5, 5, 3, 1)
            )
        else:
            check("B retry", retry(b, right, "used", value), "invalid", lowered)


def main():
    with (
        pgserver.get_server(tempfile.mkdtemp(), cleanup_mode="delete") as server,
        ExitStack() as stack,
    ):
        connections = [
            stack.enter_context(psycopg.connect(server.get_uri(), autocommit=True))
            for _ in range(3)
        ]
        for case in (
            "partial",
            "unguarded",
            "check_only",
            "blind_retry",
            "forward",
            "reverse",
            "compatible",
            "recreate",
        ):
            replay(
                *connections,
                case,
                constraint=case not in ("unguarded", "blind_retry"),
            )


if __name__ == "__main__":
    main()
