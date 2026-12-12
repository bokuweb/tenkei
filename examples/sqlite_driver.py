import json
import sqlite3
import sys


def execute(db, command):
    tag = command["tag"]
    if tag == "Start":
        db.executescript("""
            CREATE TABLE head (name TEXT, revision INTEGER, version INTEGER, writable INTEGER);
            INSERT INTO head VALUES ('Initial', 1, 1, 1);
            CREATE TABLE audit (
                id TEXT PRIMARY KEY, name TEXT, expected INTEGER, receipt INTEGER
            );
        """)
        return 0, "", None
    if tag == "Revoke":
        db.execute("UPDATE head SET writable = 0")
        return 204, "", None
    if tag != "Save":
        raise ValueError("Unknown command")

    req = command["value"]
    key, name, expected = req["operationId"], req["name"], req["expectedRevision"]
    current, writable = db.execute("SELECT revision, writable FROM head").fetchone()
    if not writable:
        return 403, "FORBIDDEN", None
    previous = db.execute(
        "SELECT name, expected, receipt FROM audit WHERE id = ?", (key,)
    ).fetchone()
    if previous:
        if previous[:2] != (name, expected):
            return 409, "OPERATION_MISMATCH", None
        return 200, "", previous[2]
    if current != expected:
        return 409, "CONFLICT", None
    db.execute(
        "UPDATE head SET name = ?, revision = revision + 1, version = version + 1 WHERE name <> ?",
        (name, name),
    )
    receipt = db.execute("SELECT revision FROM head").fetchone()[0]
    db.execute("INSERT INTO audit VALUES (?, ?, ?, ?)", (key, name, expected, receipt))
    return 200, "", receipt


def observe(db, command):
    with db:
        status, code, receipt = execute(db, command)
    name, revision, version = db.execute("SELECT name, revision, version FROM head").fetchone()
    return {
        "status": status,
        "code": code,
        "responseRevision": receipt,
        "name": name,
        "revision": revision,
        "version": version,
        "auditCount": db.execute("SELECT count(*) FROM audit").fetchone()[0],
    }


if __name__ == "__main__":
    connection = sqlite3.connect(":memory:")
    try:
        json.dump([observe(connection, command) for command in json.load(sys.stdin)], sys.stdout)
    finally:
        connection.close()
