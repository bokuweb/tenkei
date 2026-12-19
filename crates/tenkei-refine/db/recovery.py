import json
from dataclasses import asdict, dataclass
from itertools import chain, combinations, product

import leases
from time_bounds import window


@dataclass(frozen=True)
class Case:
    operation: str
    guard: str


def cases(orders):
    valid = []
    for positions in combinations(range(4), 2):
        a = iter(["A.sample", "A.apply"])
        b = iter(["B.pause", "B.resume"])
        valid.append([next(a if i in positions else b) for i in range(4)])
    if sorted(orders) != sorted(valid):
        raise ValueError("expected all six distinct recovery orders")
    for order, op, guard in product(
        orders, ("claim", "renew", "finish"), ("current_only", "sample_epoch")
    ):
        yield order, Case(op, guard)


def expected(order, case):
    op = case.operation
    epoch = token = 1
    deadline = 13
    sample = None
    sent = False
    received = op == "finish"
    for step in [
        "initial",
        *order,
        "duplicate_pause",
        "duplicate_resume",
        "retry",
        "deliver",
    ]:
        if step == "initial":
            result = 1
        elif step in ("B.pause", "B.resume"):
            epoch += 1
            result = True
        elif step == "A.sample":
            reading = 23 if epoch == 3 else (14 if op == "claim" else 10)
            sample = [epoch, reading]
            result = None
        elif step == "A.apply":
            allowed = epoch != 2 and (
                case.guard == "current_only" or sample[0] == epoch
            )
            if op == "claim":
                result = None
                if allowed:
                    result = token = 2
                    deadline = 29 if sample[0] == 3 else 20
            elif op == "renew":
                result = allowed and sample[0] != 3
                if result:
                    deadline = 16
            else:
                result = sent = allowed and sample[0] != 3
        elif step in ("duplicate_pause", "duplicate_resume"):
            result = False
        elif step == "retry":
            sample = [3, 30]
            result = None
            if not sent:
                token += 1
                result = token
                deadline = 36
        else:
            result = None if sent else True
            received = sent = True
        yield (
            step,
            {
                "result": result,
                "epoch": epoch,
                "sample": sample,
                "lease": [token, deadline],
                "remaining": 7,
                "receipt": 3,
                "sent": sent,
                "notifications": int(received),
            },
        )


def replay(observer, worker, monitor, order, case):
    sample = None
    for step, state in expected(order, case):
        result = None
        if step == "initial":
            first = result = worker.claim(10, duration=3)
            if case.operation == "finish":
                worker.receive(True)
        elif step in ("B.pause", "duplicate_pause"):
            result = monitor.transition(1)
        elif step in ("B.resume", "duplicate_resume"):
            result = monitor.transition(2)
        elif step == "A.sample":
            version = worker.epoch()
            reading = 14 if case.operation == "claim" else 10
            sample = [
                version,
                23 if "B.resume" in order[: order.index(step)] else reading,
            ]
        elif step == "A.apply":
            version, reading = sample
            if case.guard == "current_only":
                version = worker.epoch()
            lower, upper = window(reading, 1, 1)
            if case.operation == "claim":
                result = worker.claim(lower, duration=7, epoch=version)
            elif case.operation == "renew":
                result = worker.renew(first, upper, 16, "guarded", epoch=version)
            else:
                result = worker.finish(first, upper, True, epoch=version)
        elif step == "retry":
            fresh = worker.epoch()
            sample = [fresh, 30]
            lower, upper = window(sample[1], 1, 1)
            retry = result = worker.claim(lower, duration=7, epoch=fresh)
        elif step == "deliver" and retry is not None:
            worker.receive(True)
            result = worker.finish(retry, upper, True, epoch=fresh)

        actual = {
            "result": result,
            "epoch": observer.epoch(),
            "sample": sample,
            "lease": observer.lease(),
            **observer.observe(),
        }
        leases.check(order, asdict(case), step, actual, state)


def transitions():
    for epoch, name in enumerate(("pause", "resume", "pause_again", "resume_again"), 1):
        yield name, epoch, {"results": [False, True], "epoch": epoch + 1}


def transition_race(observer, a, b, epoch):
    results = leases.compete(lambda: a.transition(epoch), lambda: b.transition(epoch))
    return {"results": sorted(results), "epoch": observer.epoch()}


def run(config, orders, connect):
    for index, (order, case) in enumerate(cases(orders)):
        event = f"recovery-{index}"
        with (
            connect(config, event, seed=True) as observer,
            connect(config, event) as worker,
            connect(config, event) as monitor,
        ):
            if not observer.commit(3, True):
                raise AssertionError(event)
            replay(observer, worker, monitor, order, case)

    with (
        connect(config, "monitor", seed=True) as observer,
        connect(config, "monitor") as a,
        connect(config, "monitor") as b,
    ):
        if not observer.commit(3, True):
            raise AssertionError("monitor")
        for step, epoch, state in transitions():
            actual = transition_race(observer, a, b, epoch)
            leases.check([], "parallel", step, actual, state)


def verify(directory):
    orders = json.loads((directory / "recovery.json").read_text())
    runs = list(cases(orders))
    observations = (
        (order, asdict(case), step, state)
        for order, case in runs
        for step, state in expected(order, case)
    )
    parallel = (([], "parallel", step, state) for step, _, state in transitions())
    leases.verify_events(directory / "pg-recovery.jsonl", chain(observations, parallel))
    print(f"Verified {len(runs)} clock recovery runs and four transition races")
