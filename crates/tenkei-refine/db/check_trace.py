import argparse
import json
from collections import defaultdict
from itertools import product
from pathlib import Path


def traces(path, orders, query, cases, modes, retry_mode):
    summary, *events = map(json.loads, path.read_text().splitlines())
    if summary != {query: "unsat"}:
        raise ValueError(summary)
    runs = defaultdict(list)
    for event in events:
        key = event["index"], event["case"], event["mode"]
        if event["actual"] != event["expected"] or event["order"] != orders[key[0]]:
            raise ValueError(event)
        runs[key].append(event)

    required = set(product(range(6), cases, modes))
    if runs.keys() != required:
        raise ValueError(f"unexpected or missing runs: {runs.keys() ^ required}")
    for (index, case, mode), trace in runs.items():
        order = orders[index]
        overlap = order[1].endswith(".read")
        steps = order.copy()
        if overlap and mode == retry_mode:
            steps.append(order[-1].replace(".commit", ".retry"))
        if [e["step"] for e in trace] != steps:
            raise ValueError(f"wrong steps for {index}, {case}, {mode}")
        for event in trace:
            if event["inputs"] != cases[case]:
                raise ValueError(f"unexpected minimized inputs: {event['inputs']}")
        yield case, mode, overlap, trace
    print(f"{path.name}: verified {len(runs)} runs and {len(events)} observations")


def verify(directory):
    orders = json.loads((directory / "orders.json").read_text())
    quota = {
        "violation": {"used": 0, "capacity": 1, "lowered": 0, "raised": 1},
        "boundary": {"used": 0, "capacity": 2, "lowered": 1, "raised": 1},
    }
    for case, mode, overlap, trace in traces(
        directory / "z3.jsonl",
        orders,
        "revalidation_violation",
        quota,
        ("unguarded", "check_only", "guarded"),
        "guarded",
    ):
        final = trace[-1]["actual"][1]
        broken = final["used"] > final["capacity"]
        if broken != (overlap and case == "violation" and mode == "unguarded"):
            raise ValueError(trace[-1])

    allocations = {
        "violation": {"capacity": 2, "a": 1, "b": 2},
        "boundary": {"capacity": 3, "a": 1, "b": 2},
        "wide": {"capacity": 2147483647, "a": 1, "b": 2147483647},
    }
    for case, mode, overlap, trace in traces(
        directory / "allocations.jsonl",
        orders,
        "serialized_violation",
        allocations,
        ("repeatable_read", "serializable"),
        "serializable",
    ):
        inputs = allocations[case]
        if overlap and mode == "serializable":
            before, failed, retried = [e["actual"] for e in trace[-3:]]
            if failed != ["40001", before[1]]:
                raise ValueError(trace[-2])
            outcome = "accepted" if case == "boundary" else "rejected"
            if retried[0] != outcome:
                raise ValueError(trace[-1])
        for event in trace:
            _, state = event["actual"]
            rows = state["allocations"]
            if state["receipts"] != sorted(rows) or any(
                amount != inputs[actor.lower()] for actor, amount in rows.items()
            ):
                raise ValueError(event)
        final = trace[-1]["actual"][1]["allocations"]
        over = sum(final.values()) > inputs["capacity"]
        if over != (overlap and case != "boundary" and mode == "repeatable_read"):
            raise ValueError(trace[-1])
        if len(final) != (2 if over or case == "boundary" else 1):
            raise ValueError(trace[-1])


def dynamo_expected(event):
    result, state = event["actual"]
    if result == "23514":
        result = "condition_failed"
    elif result == "40001":
        result = "conflict"
    return [result, state]


def verify_dynamo(directory):
    def postgres_steps():
        for name in ("z3.jsonl", "allocations.jsonl"):
            with (directory / name).open() as source:
                next(source)
                yield from map(json.loads, source)

    count = 0
    with (directory / "dynamo.jsonl").open() as source:
        for pg, event in zip(postgres_steps(), map(json.loads, source), strict=True):
            expected = dynamo_expected(pg)
            if event != {**pg, "actual": expected, "expected": expected}:
                raise ValueError(event)
            count += 1
    print(f"dynamo.jsonl: matched {count} PostgreSQL observations")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("directory", type=Path)
    parser.add_argument("--dynamo", action="store_true")
    args = parser.parse_args()
    verify(args.directory)
    if args.dynamo:
        verify_dynamo(args.directory)
