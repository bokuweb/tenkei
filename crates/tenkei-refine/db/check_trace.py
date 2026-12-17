import json
import sys
from collections import defaultdict
from itertools import product
from pathlib import Path


def verify(directory):
    orders = json.loads((directory / "orders.json").read_text())
    summary, *events = map(
        json.loads, (directory / "z3.jsonl").read_text().splitlines()
    )
    if summary != {"revalidation_violation": "unsat"}:
        raise ValueError(summary)
    runs = defaultdict(list)
    for event in events:
        key = event["index"], event["case"], event["mode"]
        if event["actual"] != event["expected"] or event["order"] != orders[key[0]]:
            raise ValueError(event)
        runs[key].append(event)

    cases = {"violation": (0, 1, 0, 1), "boundary": (0, 2, 1, 1)}
    required = set(product(range(6), cases, ("unguarded", "check_only", "guarded")))
    if runs.keys() != required:
        raise ValueError(f"unexpected or missing runs: {runs.keys() ^ required}")
    for (index, case, mode), trace in runs.items():
        order = orders[index]
        overlap = order[1].endswith(".read")
        steps = order.copy()
        if overlap and mode == "guarded":
            steps.append(order[-1].replace(".commit", ".retry"))
        if [e["step"] for e in trace] != steps:
            raise ValueError(f"wrong steps for {index}, {case}, {mode}")
        for event in trace:
            values = event["inputs"]
            if (
                tuple(values[k] for k in ("used", "capacity", "lowered", "raised"))
                != cases[case]
            ):
                raise ValueError(f"unexpected minimized inputs: {values}")
        final = trace[-1]["actual"][1]
        broken = final["used"] > final["capacity"]
        if broken != (overlap and case == "violation" and mode == "unguarded"):
            raise ValueError(trace[-1])
    print(f"Verified {len(runs)} runs and {len(events)} observations")


if __name__ == "__main__":
    verify(Path(sys.argv[1]))
