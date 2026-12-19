import json
from dataclasses import asdict, dataclass
from itertools import product

import leases


@dataclass(frozen=True)
class Case:
    operation: str
    offset: int
    clock: str


def validate(orders):
    steps = ["A.sample", "A.apply"]
    valid = [steps[:i] + ["B.tick"] + steps[i:] for i in range(3)]
    if sorted(orders) != sorted(valid):
        raise ValueError("expected all three distinct clock orders")


def cases(orders):
    validate(orders)
    for order, op, offset, clock in product(
        orders, ("claim", "renew", "finish"), (-1, 0, 1), ("sampled", "stored")
    ):
        yield order, Case(op, offset, clock)


def expected(order, case):
    tick = 10
    sample = None
    token, deadline = 1, 11
    sent = False
    for step in ["initial", *order, "rewind"]:
        if step == "initial":
            result = 1
        elif step == "A.sample":
            result = sample = tick + case.offset
        elif step == "B.tick":
            tick = 11
            result = True
        elif step == "rewind":
            result = False
        else:
            now = tick if case.clock == "stored" else sample
            if case.operation == "claim":
                result = None
                if now >= 11:
                    token = result = 2
                    deadline = now + 1
            elif case.operation == "renew":
                result = now < 11
                if result:
                    deadline = 14
            else:
                sent = result = now < 11
        yield (
            step,
            {
                "result": result,
                "tick": tick,
                "sample": sample,
                "lease": [token, deadline],
                "remaining": 7,
                "receipt": 3,
                "sent": sent,
                "notifications": int(case.operation == "finish"),
            },
        )


def replay(observer, worker, clock, order, case):
    sample = None
    for step, state in expected(order, case):
        if step == "initial":
            token = result = observer.claim(10)
            if case.operation == "finish":
                observer.receive(True)
        elif step == "A.sample":
            result = sample = worker.tick() + case.offset
        elif step == "B.tick":
            result = clock.advance(11)
        elif step == "rewind":
            result = clock.advance(10)
        else:
            now = None if case.clock == "stored" else sample
            if case.operation == "claim":
                result = worker.claim(now)
            elif case.operation == "renew":
                result = worker.renew(token, now, 14, "guarded")
            else:
                result = worker.finish(token, now, True)
        actual = {
            "result": result,
            "tick": observer.tick(),
            "sample": sample,
            "lease": observer.lease(),
            **observer.observe(),
        }
        leases.check(order, asdict(case), step, actual, state)


def run(config, orders, connect):
    for index, (order, case) in enumerate(cases(orders)):
        event = f"clock-{index}"
        with (
            connect(config, event, seed=True) as observer,
            connect(config, event) as worker,
            connect(config, event) as clock,
        ):
            if not observer.commit(3, True):
                raise AssertionError(event)
            replay(observer, worker, clock, order, case)


def verify(directory):
    orders = json.loads((directory / "clocks.json").read_text())
    scenarios = list(cases(orders))
    observations = (
        (order, asdict(case), step, state)
        for order, case in scenarios
        for step, state in expected(order, case)
    )
    path = directory / "pg-clocks.jsonl"
    leases.verify_events(path, observations)
    decisions = deadlines = 0
    with path.open() as source:
        writes = (
            row["actual"] for row in map(json.loads, source) if row["step"] == "A.apply"
        )
        for sampled, stored in zip(writes, writes, strict=True):
            if sampled["result"] != stored["result"]:
                decisions += 1
            elif sampled["lease"] != stored["lease"]:
                deadlines += 1
    if (decisions, deadlines) != (12, 1):
        raise ValueError((decisions, deadlines))
    print(
        f"Verified {len(scenarios)} clock schedules, {decisions} different outcomes and {deadlines} deadline difference"
    )
