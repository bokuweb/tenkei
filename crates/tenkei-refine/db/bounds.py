import json
from dataclasses import asdict, dataclass
from itertools import product

import clocks
import leases
from time_bounds import window


@dataclass(frozen=True)
class Case:
    operation: str
    offset: int | None


def cases(orders):
    clocks.validate(orders)
    for order, operation, offset in product(
        orders, ("claim", "renew", "finish"), (None, -1, 0, 1)
    ):
        yield order, Case(operation, offset)


def expected(order, case):
    stalled = case.offset is None
    op = case.operation
    tick = reference = 10
    sample = None
    token, deadline = 1, 11
    sent = False
    received = op == "finish"
    for step in [
        "initial",
        *order,
        "retry_12",
        "retry_13",
        "tick_14",
        "recover",
        "deliver",
    ]:
        result = None
        if step == "initial":
            result = 1
        elif step == "A.sample":
            sample = result = tick if stalled else reference + case.offset
        elif step == "B.tick":
            reference = 11
        elif step == "A.apply":
            if op == "claim":
                if sample == 12:
                    result = token = 2
                    deadline = 18
            elif op == "renew":
                result = stalled
                if result:
                    deadline = 14
            else:
                result = sent = stalled
        elif step in ("retry_12", "retry_13"):
            reference += 1
            sample = tick if stalled else reference - 1
            if not stalled and reference == 13 and token == 1:
                result = token = 2
                deadline = 18
        elif step == "tick_14":
            reference = 14
            if stalled:
                tick = 14
                result = True
        elif step == "recover":
            sample = 14 if stalled else 13
            if stalled and not sent:
                result = token = 2
                deadline = 21
        elif not sent:
            sample = 14 if stalled else 15
            received = sent = result = True
        yield (
            step,
            {
                "result": result,
                "reference": reference,
                "sample": sample,
                "tick": tick,
                "lease": [token, deadline],
                "remaining": 7,
                "receipt": 3,
                "sent": sent,
                "notifications": int(received),
            },
        )


def replay(observer, owner, successor, order, case):
    reference = 10
    sample = acquired = None
    stalled = case.offset is None
    for step, state in expected(order, case):
        result = None
        if step == "initial":
            first = result = owner.claim(10)
            if case.operation == "finish":
                owner.receive(True)
        elif step == "A.sample":
            sample = result = owner.tick() if stalled else reference + case.offset
        elif step == "B.tick":
            reference += 1
        elif step == "A.apply":
            lower, upper = (None, None) if stalled else window(sample, 1, 1)
            if case.operation == "claim":
                result = acquired = successor.claim(lower, duration=7)
            elif case.operation == "renew":
                result = owner.renew(first, upper, 14, "guarded")
            else:
                result = owner.finish(first, upper, True)
        elif step == "tick_14":
            reference = 14
            if stalled:
                result = observer.advance(reference)
        elif step in ("retry_12", "retry_13", "recover"):
            if step != "recover":
                reference += 1
            sample = successor.tick() if stalled else reference - 1
            lower = None if stalled else window(sample, 1, 1)[0]
            result = successor.claim(lower, duration=7)
            if result is not None:
                acquired = result
        elif acquired is not None:
            successor.receive(True)
            sample = successor.tick() if stalled else reference + 1
            upper = None if stalled else window(sample, 1, 1)[1]
            result = successor.finish(acquired, upper, True)
        actual = {
            "result": result,
            "reference": reference,
            "sample": sample,
            "tick": observer.tick(),
            "lease": observer.lease(),
            **observer.observe(),
        }
        leases.check(order, asdict(case), step, actual, state)


def run(config, orders, connect):
    for index, (order, case) in enumerate(cases(orders)):
        event = f"bounds-{index}"
        with (
            connect(config, event, seed=True) as observer,
            connect(config, event) as owner,
            connect(config, event) as successor,
        ):
            if not observer.commit(3, True):
                raise AssertionError(event)
            replay(observer, owner, successor, order, case)


def verify(directory):
    results = json.loads((directory / "time-bounds.json").read_text())
    if results != {
        "early_takeover": "unsat",
        "late_write": "unsat",
        "blocked_takeover": "unsat",
        "expired_on_claim": "unsat",
        "fast_clock": "sat",
        "excess_lag": "sat",
        "tight_threshold": "sat",
    }:
        raise ValueError(results)
    orders = json.loads((directory / "clocks.json").read_text())
    runs = list(cases(orders))
    observations = (
        (order, asdict(case), step, state)
        for order, case in runs
        for step, state in expected(order, case)
    )
    leases.verify_events(directory / "pg-bounds.jsonl", observations)
    print(f"Verified {len(runs)} stalled and bounded clock runs")
