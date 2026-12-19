# /// script
# requires-python = ">=3.12,<3.13"
# dependencies = ["pgserver==0.1.4", "psycopg[binary]==3.3.10", "boto3==1.45.0"]
# ///

import argparse
import json
import os
import subprocess
import sys
import tempfile
from contextlib import closing, contextmanager
from pathlib import Path

CRASH = 73
RENEWAL_CHECKS = {
    "guarded": {"token", "deadline"},
    "token_only": {"token"},
    "deadline_only": {"deadline"},
}


class Postgres:
    def __init__(self, db, event):
        self.db = db
        self.event = event

    def commit(self, units, durable):
        from psycopg.errors import UniqueViolation

        try:
            with self.db.transaction():
                self.db.execute(
                    "UPDATE stock SET remaining=remaining-%s WHERE id=%s",
                    (units, self.event),
                )
                self.db.execute(
                    "INSERT INTO receipts(id, units, sent) VALUES (%s,%s,%s)",
                    (self.event, units, False if durable else None),
                )
        except UniqueViolation:
            return False
        return True

    def receive(self, dedup):
        action = "DO NOTHING" if dedup else "DO UPDATE SET n=effects.n+1"
        self.db.execute(
            "INSERT INTO effects VALUES (%s,1) ON CONFLICT (id) " + action,
            (self.event,),
        )

    def epoch(self):
        return self.db.execute(
            "SELECT clock_epoch FROM receipts WHERE id=%s", (self.event,)
        ).fetchone()["clock_epoch"]

    def transition(self, expected):
        result = self.db.execute(
            "UPDATE receipts SET clock_epoch=clock_epoch+1 WHERE id=%s AND clock_epoch=%s",
            (self.event, expected),
        )
        return result.rowcount == 1

    def tick(self):
        return self.db.execute(
            "SELECT tick FROM receipts WHERE id=%s", (self.event,)
        ).fetchone()["tick"]

    def advance(self, until):
        result = self.db.execute(
            "UPDATE receipts SET tick=%s WHERE id=%s AND tick<%s",
            (until, self.event, until),
        )
        return result.rowcount == 1

    def claim(self, now, *, duration=1, epoch=1):
        if epoch % 2 == 0:
            return None
        row = self.db.execute(
            """UPDATE receipts SET token=token+1, deadline=coalesce(%s,tick)+%s
            WHERE id=%s AND clock_epoch=%s AND NOT sent AND deadline<=coalesce(%s,tick) RETURNING token""",
            (now, duration, self.event, epoch, now),
        ).fetchone()
        return row["token"] if row else None

    def renew(self, token, now, until, mode, *, epoch=1):
        if epoch % 2 == 0:
            return False
        checks = RENEWAL_CHECKS[mode]
        result = self.db.execute(
            """UPDATE receipts SET deadline=%s
            WHERE id=%s AND clock_epoch=%s AND NOT sent AND deadline<%s
            AND (NOT %s OR token=%s) AND (NOT %s OR deadline>coalesce(%s,tick))""",
            (
                until,
                self.event,
                epoch,
                until,
                "token" in checks,
                token,
                "deadline" in checks,
                now,
            ),
        )
        return result.rowcount == 1

    def finish(self, token, now, fenced, *, epoch=1):
        if epoch % 2 == 0:
            return False
        result = self.db.execute(
            """UPDATE receipts SET sent=true WHERE id=%s AND clock_epoch=%s AND NOT sent
            AND (NOT %s OR (token=%s AND deadline>coalesce(%s,tick)))""",
            (self.event, epoch, fenced, token, now),
        )
        return result.rowcount == 1

    def lease(self):
        row = self.db.execute(
            "SELECT token, deadline FROM receipts WHERE id=%s", (self.event,)
        ).fetchone()
        return [row["token"], row["deadline"]]

    def observe(self):
        return self.db.execute(
            """SELECT remaining, units AS receipt, sent, coalesce(n,0) AS notifications
            FROM stock LEFT JOIN receipts USING(id) LEFT JOIN effects USING(id)
            WHERE id=%s""",
            (self.event,),
        ).fetchone()


class Dynamo:
    def __init__(self, run):
        self.run = run

    def commit(self, units, durable):
        from dynamo_z3 import number

        run = self.run
        receipt = {**run.key("/receipt"), "units": number(units)}
        if durable:
            receipt.update(
                sent=number(0),
                token=number(0),
                deadline=number(0),
                tick=number(10),
                clock_epoch=number(1),
            )
        update = {
            "TableName": run.table,
            "Key": run.key(),
            "UpdateExpression": "SET #r = #r - :units",
            "ConditionExpression": "#r >= :units",
            "ExpressionAttributeNames": {"#r": "remaining"},
            "ExpressionAttributeValues": {":units": number(units)},
        }
        put = {
            "TableName": run.table,
            "Item": receipt,
            "ConditionExpression": "attribute_not_exists(pk)",
        }
        try:
            run.client.transact_write_items(
                TransactItems=[{"Update": update}, {"Put": put}]
            )
        except run.client.exceptions.TransactionCanceledException as error:
            codes = [
                r.get("Code") for r in error.response.get("CancellationReasons", [])
            ]
            if codes != ["None", "ConditionalCheckFailed"]:
                raise
            return False
        return True

    def receive(self, dedup):
        from dynamo_z3 import number

        run = self.run
        condition = {"ConditionExpression": "attribute_not_exists(pk)"} if dedup else {}
        try:
            run.client.update_item(
                TableName=run.table,
                Key=run.key("/effect"),
                UpdateExpression="ADD n :one",
                ExpressionAttributeValues={":one": number(1)},
                **condition,
            )
        except run.client.exceptions.ConditionalCheckFailedException:
            if not dedup:
                raise

    def epoch(self):
        return self.run.read("/receipt")["clock_epoch"]

    def transition(self, expected):
        from dynamo_z3 import number

        run = self.run
        try:
            run.client.update_item(
                TableName=run.table,
                Key=run.key("/receipt"),
                UpdateExpression="SET clock_epoch = :next",
                ConditionExpression="clock_epoch = :expected",
                ExpressionAttributeValues={
                    ":expected": number(expected),
                    ":next": number(expected + 1),
                },
            )
        except run.client.exceptions.ConditionalCheckFailedException:
            return False
        return True

    def tick(self):
        return self.run.read("/receipt")["tick"]

    def advance(self, until):
        from dynamo_z3 import number

        run = self.run
        try:
            run.client.update_item(
                TableName=run.table,
                Key=run.key("/receipt"),
                UpdateExpression="SET #tick = :until",
                ConditionExpression="#tick < :until",
                ExpressionAttributeNames={"#tick": "tick"},
                ExpressionAttributeValues={":until": number(until)},
            )
        except run.client.exceptions.ConditionalCheckFailedException:
            return False
        return True

    @staticmethod
    def clock(now, names, values):
        from dynamo_z3 import number

        if now is None:
            names["#tick"] = "tick"
            return "#tick"
        values[":now"] = number(now)
        return ":now"

    def claim(self, now, *, duration=1, epoch=1):
        if epoch % 2 == 0:
            return None
        from dynamo_z3 import number

        run = self.run
        names = {"#s": "sent", "#t": "token", "#d": "deadline"}
        values = {
            ":epoch": number(epoch),
            ":zero": number(0),
            ":one": number(1),
            ":duration": number(duration),
        }
        clock = self.clock(now, names, values)
        try:
            result = run.client.update_item(
                TableName=run.table,
                Key=run.key("/receipt"),
                UpdateExpression=f"SET #t = #t + :one, #d = {clock} + :duration",
                ConditionExpression=f"clock_epoch = :epoch AND #s = :zero AND #d <= {clock}",
                ExpressionAttributeNames=names,
                ExpressionAttributeValues=values,
                ReturnValues="UPDATED_NEW",
            )
        except run.client.exceptions.ConditionalCheckFailedException:
            return None
        return int(result["Attributes"]["token"]["N"])

    def renew(self, token, now, until, mode, *, epoch=1):
        if epoch % 2 == 0:
            return False
        from dynamo_z3 import number

        checks = RENEWAL_CHECKS[mode]
        run = self.run
        names = {"#s": "sent", "#d": "deadline"}
        values = {":epoch": number(epoch), ":zero": number(0), ":until": number(until)}
        condition = "clock_epoch = :epoch AND #s = :zero AND #d < :until"
        if "token" in checks:
            names["#t"] = "token"
            values[":token"] = number(token)
            condition += " AND #t = :token"
        if "deadline" in checks:
            condition += f" AND #d > {self.clock(now, names, values)}"
        try:
            run.client.update_item(
                TableName=run.table,
                Key=run.key("/receipt"),
                UpdateExpression="SET #d = :until",
                ConditionExpression=condition,
                ExpressionAttributeNames=names,
                ExpressionAttributeValues=values,
            )
        except run.client.exceptions.ConditionalCheckFailedException:
            return False
        return True

    def finish(self, token, now, fenced, *, epoch=1):
        if epoch % 2 == 0:
            return False
        from dynamo_z3 import number

        run = self.run
        names = {"#s": "sent"}
        values = {":epoch": number(epoch), ":zero": number(0), ":one": number(1)}
        condition = "clock_epoch = :epoch AND #s = :zero"
        if fenced:
            names.update({"#t": "token", "#d": "deadline"})
            values[":token"] = number(token)
            condition += f" AND #t = :token AND #d > {self.clock(now, names, values)}"
        try:
            run.client.update_item(
                TableName=run.table,
                Key=run.key("/receipt"),
                UpdateExpression="SET #s = :one",
                ConditionExpression=condition,
                ExpressionAttributeNames=names,
                ExpressionAttributeValues=values,
            )
        except run.client.exceptions.ConditionalCheckFailedException:
            return False
        return True

    def lease(self):
        row = self.run.read("/receipt")
        return [row["token"], row["deadline"]]

    def observe(self):
        receipt = self.run.read("/receipt") or {}
        effect = self.run.read("/effect") or {}
        return {
            "remaining": self.run.read()["remaining"],
            "receipt": receipt.get("units"),
            "sent": bool(receipt["sent"]) if "sent" in receipt else None,
            "notifications": effect.get("n", 0),
        }


@contextmanager
def database(port):
    if port is None:
        import pgserver
        import psycopg

        with pgserver.get_server(tempfile.mkdtemp(), cleanup_mode="delete") as server:
            uri = server.get_uri()
            with psycopg.connect(uri, autocommit=True) as db:
                db.execute(
                    "CREATE TABLE stock (id text PRIMARY KEY, remaining int NOT NULL CHECK (remaining >= 0))"
                )
                db.execute(
                    """CREATE TABLE receipts (
                        id text PRIMARY KEY, units int NOT NULL, sent boolean,
                        token bigint NOT NULL DEFAULT 0, deadline bigint NOT NULL DEFAULT 0,
                        tick bigint NOT NULL DEFAULT 10, clock_epoch bigint NOT NULL DEFAULT 1
                    )"""
                )
                db.execute("CREATE TABLE effects (id text PRIMARY KEY, n int NOT NULL)")
                yield {"uri": uri}
    else:
        from dynamo_z3 import create_table, local_client

        with closing(local_client(port)) as client:
            table = create_table(client)
            try:
                yield {"port": port, "table": table}
            finally:
                client.delete_table(TableName=table)


@contextmanager
def connect(config, event, seed=False):
    if "uri" in config:
        import psycopg
        from psycopg.rows import dict_row

        with psycopg.connect(
            config["uri"], autocommit=True, row_factory=dict_row
        ) as db:
            if seed:
                db.execute("INSERT INTO stock VALUES (%s,10)", (event,))
            yield Postgres(db, event)
    else:
        from dynamo_z3 import Run, local_client

        with closing(local_client(config["port"])) as client:
            initial = {"remaining": 10} if seed else None
            yield Dynamo(Run(client, config["table"], initial, prefix=event))


def worker(db, mode, action):
    durable = mode != "direct"
    if isinstance(action, list):
        for step in action:
            if step == "B.crash":
                os._exit(CRASH)
            if step == "A.commit":
                if not db.commit(3, durable):
                    raise AssertionError("unexpected duplicate")
            elif step == "A.receive":
                db.receive(mode == "dedup")
            elif step == "A.ack" and durable:
                db.finish(token=None, now=None, fenced=False)
    elif action in ("retry", "mismatch"):
        units = 3 if action == "retry" else 4
        created = db.commit(units, durable)
        if created and not durable:
            db.receive(False)
        saved = db.observe()["receipt"]
        return saved if saved == units else "mismatch"
    elif db.observe()["sent"] is False:
        db.receive(mode == "dedup")
        db.finish(token=None, now=None, fenced=False)
        return "delivered"


def launch(config, event, mode, action):
    result = subprocess.run(
        [sys.executable, __file__, "--worker"],
        input=json.dumps([config, event, mode, action]),
        check=False,
        capture_output=True,
        text=True,
        timeout=30,
    )
    crash = isinstance(action, list)
    if result.returncode != (CRASH if crash else 0):
        raise RuntimeError((event, action, result.returncode, result.stderr))
    if not crash:
        return json.loads(result.stdout)


def replay(config, order, mode):
    cut = order.index("B.crash")
    event = f"{mode}-{cut}"
    durable = mode != "direct"
    expected = {
        "remaining": 7 if cut else 10,
        "receipt": 3 if cut else None,
        "sent": cut == 3 if durable and cut else None,
        "notifications": int(cut >= 2),
    }
    with connect(config, event, seed=True) as observer:
        for step in ("crash", "retry", "restart", "restart_again", "mismatch"):
            result = launch(config, event, mode, order if step == "crash" else step)
            reply = None
            if step == "retry":
                reply = 3
                if not cut:
                    expected.update(
                        remaining=7,
                        receipt=3,
                        sent=False if durable else None,
                        notifications=int(not durable),
                    )
            elif step == "restart" and durable and cut != 3:
                reply = "delivered"
                expected.update(
                    sent=True, notifications=2 if mode == "outbox" and cut == 2 else 1
                )
            elif step == "mismatch":
                reply = "mismatch"
            actual = observer.observe()
            trace = {
                "order": order,
                "mode": mode,
                "step": step,
                "request_id": event,
                "reply": result,
                "actual": actual,
                "expected": expected,
            }
            print(json.dumps(trace), flush=True)
            if result != reply or actual != expected:
                raise AssertionError((event, step, result, reply, actual, expected))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--orders", type=Path, required=True)
    parser.add_argument("--port", type=int)
    scenarios = parser.add_mutually_exclusive_group()
    import recovery

    import bounds
    import clocks
    import leases
    import renewals

    for module in (leases, renewals, clocks, bounds, recovery):
        scenarios.add_argument(
            f"--{module.__name__}", dest="scenario", action="store_const", const=module
        )
    args = parser.parse_args()
    orders = json.loads(args.orders.read_text())
    if args.scenario:
        with database(args.port) as config:
            args.scenario.run(config, orders, connect)
        return
    steps = ["A.commit", "A.receive", "A.ack"]
    valid = [steps[:i] + ["B.crash"] + steps[i:] for i in range(4)]
    if sorted(orders) != sorted(valid):
        raise ValueError("expected all four distinct crash orders")
    with database(args.port) as config:
        for order in orders:
            for mode in ("direct", "outbox", "dedup"):
                replay(config, order, mode)


if __name__ == "__main__":
    if sys.argv[1:] == ["--worker"]:
        config, event, mode, action = json.load(sys.stdin)
        with connect(config, event) as db:
            print(json.dumps(worker(db, mode, action)))
    else:
        main()
