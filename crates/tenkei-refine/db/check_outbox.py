import json
import sys
from itertools import product
from pathlib import Path

import bounds
import clocks
import leases
import recovery
import renewals


def verify(directory):
    orders = json.loads((directory / "outbox.json").read_text())
    actions = ["A.commit", "A.receive", "A.ack"]
    if sorted(orders) != sorted(
        actions[:cut] + ["B.crash"] + actions[cut:] for cut in range(4)
    ):
        raise ValueError(orders)

    final_counts = {
        "direct": [1, 0, 1, 1],
        "outbox": [1, 1, 2, 1],
        "dedup": [1, 1, 1, 1],
    }
    steps = ["crash", "retry", "restart", "restart_again", "mismatch"]
    cases = product(orders, final_counts, steps)
    with (directory / "pg-outbox.jsonl").open() as source:
        for (order, mode, step), event in zip(
            cases, map(json.loads, source), strict=True
        ):
            if (event["order"], event["mode"], event["step"]) != (order, mode, step):
                raise ValueError(event)
            cut = order.index("B.crash")
            reply = {"retry": 3, "mismatch": "mismatch"}.get(step)
            if step == "restart" and mode != "direct" and cut < 3:
                reply = "delivered"
            if event["request_id"] != f"{mode}-{cut}" or event["reply"] != reply:
                raise ValueError(event)
            committed = step != "crash" or cut > 0
            recovered = step not in ("crash", "retry")
            sent = None
            if committed and mode != "direct":
                sent = recovered or cut == 3
            count = int(cut >= 2)
            if recovered or (mode == "direct" and committed):
                count = final_counts[mode][cut]
            state = {
                "remaining": 7 if committed else 10,
                "receipt": 3 if committed else None,
                "sent": sent,
                "notifications": count,
            }
            if event["actual"] != state or event["expected"] != state:
                raise ValueError(event)
    print(
        f"Verified {len(orders) * len(final_counts)} crash runs and {len(steps)} observations per run"
    )


if __name__ == "__main__":
    directory = Path(sys.argv[1])
    verify(directory)
    leases.verify(directory)
    renewals.verify(directory)
    clocks.verify(directory)
    bounds.verify(directory)
    recovery.verify(directory)
