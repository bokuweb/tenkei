import json
from concurrent.futures import ThreadPoolExecutor
from itertools import combinations, product
from threading import Barrier

MODES = ("no_fence", "fence_only", "guarded")


def validate(orders):
    valid = []
    for positions in combinations(range(6), 2):
        a = iter(["A.receive", "A.ack"])
        b = iter(["B.expire", "B.claim", "B.receive", "B.ack"])
        valid.append([next(a if i in positions else b) for i in range(6)])
    if sorted(orders) != sorted(valid):
        raise ValueError("expected all fifteen distinct lease orders")


def expected(order, mode):
    sent = False
    count = 0
    token = 1
    expired = False
    for step in ["initial", *order, "reclaim"]:
        result = None
        if step == "initial":
            result = [1, None]
        elif step == "B.expire":
            expired = True
        elif step == "B.claim" and not sent:
            token = result = 2
        elif step == "A.receive" or (step == "B.receive" and token == 2):
            count = count + 1 if mode == "fence_only" else 1
        elif step == "A.ack":
            result = not sent and (not expired or mode == "no_fence")
            sent |= result
        elif step == "B.ack" and token == 2:
            result = not sent
            sent = True
        yield (
            step,
            {
                "result": result,
                "lease": [token, 10 + token],
                "remaining": 7,
                "receipt": 3,
                "sent": sent,
                "notifications": count,
            },
        )


def replay(observer, a, b, order, mode):
    now = 10
    tokens = {}
    for step, state in expected(order, mode):
        result = None
        if step == "initial":
            tokens["A"] = a.claim(now)
            result = [tokens["A"], b.claim(now)]
        elif step == "B.expire":
            now = 11
        elif step == "B.claim":
            tokens["B"] = result = b.claim(now)
        elif step == "reclaim":
            result = a.claim(12)
        else:
            actor, action = step.split(".")
            worker = a if actor == "A" else b
            if tokens[actor] is not None:
                if action == "receive":
                    worker.receive(mode != "fence_only")
                else:
                    result = worker.finish(tokens[actor], now, mode != "no_fence")
        actual = {"result": result, "lease": observer.lease(), **observer.observe()}
        yield step, actual, state


def compete(first, second):
    ready = Barrier(2, timeout=10)

    def start(operation):
        ready.wait()
        return operation()

    with ThreadPoolExecutor(max_workers=2) as pool:
        return list(pool.map(start, (first, second)))


def race(observer, a, b, now):
    results = compete(lambda: a.claim(now), lambda: b.claim(now))
    winners = [token for token in results if token is not None]
    return [winners, observer.lease(), observer.observe()]


def check(order, mode, step, actual, state):
    event = {
        "order": order,
        "mode": mode,
        "step": step,
        "actual": actual,
        "expected": state,
    }
    print(json.dumps(event), flush=True)
    if actual != state:
        raise AssertionError(event)


def run(config, orders, connect):
    validate(orders)
    cases = [
        (f"{i}-{mode}", order, mode)
        for (i, order), mode in product(enumerate(orders), MODES)
    ]
    cases.append(("race", [], "parallel"))
    for event, order, mode in cases:
        with (
            connect(config, event, seed=True) as observer,
            connect(config, event) as a,
            connect(config, event) as b,
        ):
            if not observer.commit(3, True):
                raise AssertionError(event)
            if mode == "parallel":
                for step, now, state in parallel_states():
                    check(order, mode, step, race(observer, a, b, now), state)
            else:
                for step, actual, state in replay(observer, a, b, order, mode):
                    check(order, mode, step, actual, state)


def parallel_states():
    pending = {"remaining": 7, "receipt": 3, "sent": False, "notifications": 0}
    yield "claim", 10, [[1], [1, 11], pending]
    yield "takeover", 11, [[2], [2, 12], pending]


def verify(directory):
    orders = json.loads((directory / "leases.json").read_text())
    validate(orders)

    def observations():
        for order, mode in product(orders, MODES):
            for step, state in expected(order, mode):
                yield order, mode, step, state
        for step, _, state in parallel_states():
            yield [], "parallel", step, state

    verify_events(directory / "pg-leases.jsonl", observations())
    print(
        f"Verified {len(orders) * len(MODES)} lease schedules and two concurrent claims"
    )


def verify_events(path, observations):
    with path.open() as source:
        for (order, mode, step, state), event in zip(
            observations, map(json.loads, source), strict=True
        ):
            if event != {
                "order": order,
                "mode": mode,
                "step": step,
                "actual": state,
                "expected": state,
            }:
                raise ValueError(event)
