# /// script
# requires-python = ">=3.12,<3.13"
# dependencies = ["boto3==1.45.0"]
# ///

import argparse
import json
import sys
from contextlib import redirect_stdout
from itertools import groupby
from operator import itemgetter
from pathlib import Path
from uuid import uuid4

import boto3
from botocore.config import Config

from check_trace import dynamo_expected, verify


def number(value):
    return {"N": str(value)}


class Run:
    def __init__(self, client, table, initial, *, prefix=None):
        self.client = client
        self.table = table
        self.prefix = prefix or uuid4().hex
        if initial is None:
            return
        client.put_item(
            TableName=table,
            Item={**self.key(), **{k: number(v) for k, v in initial.items()}},
            ConditionExpression="attribute_not_exists(pk)",
        )

    def key(self, suffix=""):
        return {"pk": {"S": self.prefix + suffix}}

    def read(self, suffix=""):
        item = self.client.get_item(
            TableName=self.table, Key=self.key(suffix), ConsistentRead=True
        ).get("Item")
        if item is None:
            return None
        return {k: int(v["N"]) for k, v in item.items() if k != "pk"}

    def update(self, mode, snapshot, field, value):
        candidate = {**snapshot, field: value}
        if not 0 <= candidate["used"] <= candidate["capacity"]:
            return "invalid"
        names = {"#field": field, "#v": "version"}
        values = {":value": number(value), ":one": number(1)}
        condition = {}
        if mode in ("check_only", "guarded"):
            other, op = {"used": ("capacity", ">="), "capacity": ("used", "<=")}[field]
            names["#other"] = other
            condition["ConditionExpression"] = f"#other {op} :value"
        if mode == "guarded":
            names["#g"] = "generation"
            values[":v"] = number(snapshot["version"])
            values[":g"] = number(snapshot["generation"])
            condition["ConditionExpression"] += " AND #v = :v AND #g = :g"
        try:
            self.client.update_item(
                TableName=self.table,
                Key=self.key(),
                UpdateExpression="SET #field = :value, #v = #v + :one",
                ExpressionAttributeNames=names,
                ExpressionAttributeValues=values,
                **condition,
            )
        except self.client.exceptions.ConditionalCheckFailedException:
            return "condition_failed" if mode == "check_only" else "conflict"
        return "updated"

    def allocate(self, mode, snapshot, actor, units):
        if snapshot["remaining"] < units:
            return "rejected"
        puts = [
            {
                "Put": {
                    "TableName": self.table,
                    "Item": {**self.key(kind + actor), "units": number(units)},
                    "ConditionExpression": "attribute_not_exists(pk)",
                }
            }
            for kind in ("receipt", "allocation")
        ]
        values = {":units": number(units)}
        update = {
            "TableName": self.table,
            "Key": self.key(),
            "UpdateExpression": "SET #r = #r - :units",
            "ExpressionAttributeNames": {"#r": "remaining"},
            "ExpressionAttributeValues": values,
        }
        if mode == "serializable":
            values[":seen"] = number(snapshot["remaining"])
            update["ConditionExpression"] = "#r = :seen"
        try:
            self.client.transact_write_items(TransactItems=[*puts, {"Update": update}])
        except self.client.exceptions.TransactionCanceledException as error:
            codes = [
                r.get("Code") for r in error.response.get("CancellationReasons", [])
            ]
            if mode != "serializable" or codes != [
                "None",
                "None",
                "ConditionalCheckFailed",
            ]:
                raise
            return "conflict"
        return "accepted"

    def observe(self, capacity):
        allocations, receipts = [
            {
                actor: item["units"]
                for actor in "AB"
                if (item := self.read(kind + actor)) is not None
            }
            for kind in ("allocation", "receipt")
        ]
        balance = self.read()
        if (
            receipts != allocations
            or balance["remaining"] + sum(allocations.values()) != capacity
        ):
            raise AssertionError((balance, allocations, receipts))
        return {"allocations": allocations, "receipts": sorted(receipts)}


def replay(client, table, events):
    inputs = events[0]["inputs"]
    capacity = inputs["capacity"]
    multi = "a" in inputs
    if multi:
        run = Run(client, table, {"remaining": capacity})
    else:
        run = Run(
            client,
            table,
            {
                "used": inputs["used"],
                "capacity": capacity,
                "version": 1,
                "generation": 1,
            },
        )
        changes = {
            "A": ("capacity", inputs["lowered"]),
            "B": ("used", inputs["raised"]),
        }
    snapshots = {}
    for event in events:
        actor, step = event["step"].split(".")
        if step in ("read", "retry"):
            snapshots[actor] = run.read()
        snapshot = snapshots[actor]
        if step == "read":
            result = capacity - snapshot["remaining"] if multi else snapshot
        elif multi:
            result = run.allocate(event["mode"], snapshot, actor, inputs[actor.lower()])
        else:
            result = run.update(event["mode"], snapshot, *changes[actor])
        state = run.observe(capacity) if multi else run.read()
        event["expected"] = dynamo_expected(event)
        event["actual"] = [result, state]
        print(json.dumps(event), flush=True)
        if event["actual"] != event["expected"]:
            raise AssertionError(event)


def local_client(port):
    return boto3.client(
        "dynamodb",
        endpoint_url=f"http://127.0.0.1:{port}",
        region_name="us-east-1",
        aws_access_key_id="local",
        aws_secret_access_key="local",
        config=Config(proxies={}, retries={"max_attempts": 0}),
    )


def create_table(client):
    table = "tenkei-" + uuid4().hex
    client.create_table(
        TableName=table,
        KeySchema=[{"AttributeName": "pk", "KeyType": "HASH"}],
        AttributeDefinitions=[{"AttributeName": "pk", "AttributeType": "S"}],
        BillingMode="PAY_PER_REQUEST",
    )
    return table


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--results", type=Path, required=True)
    parser.add_argument("--port", type=int, required=True)
    args = parser.parse_args()
    with redirect_stdout(sys.stderr):
        verify(args.results)
    client = local_client(args.port)
    table = create_table(client)
    try:
        for filename in ("z3.jsonl", "allocations.jsonl"):
            _, *events = map(
                json.loads, (args.results / filename).read_text().splitlines()
            )
            for _, run in groupby(events, itemgetter("case", "index", "mode")):
                replay(client, table, list(run))
    finally:
        client.delete_table(TableName=table)


if __name__ == "__main__":
    main()
