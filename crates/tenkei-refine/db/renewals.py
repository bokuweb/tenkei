import json
from itertools import chain, combinations, product

import leases

MODES = ("token_only", "deadline_only", "guarded")
REQUESTS = {"A.renew": 14, "A.repeat": 14, "A.older": 13}


def validate(orders):
    valid = []
    for positions in combinations(range(6), 3):
        a = iter(REQUESTS)
        b = iter(["B.expire", "B.claim", "B.complete"])
        valid.append([next(a if i in positions else b) for i in range(6)])
    if sorted(orders) != sorted(valid):
        raise ValueError("expected all twenty distinct renewal orders")


def expected(order, mode):
    token, deadline = 1, 11
    sent = False
    for step in ["initial", *order, "A.complete", "after_send"]:
        result = None
        if step == "initial":
            result = 1
        elif step in REQUESTS:
            at = order.index(step)
            allowed = at < order.index("B.expire")
            if mode == "token_only":
                allowed = at < order.index("B.claim")
            elif mode == "deadline_only" and token == 2:
                allowed = at < order.index("B.complete")
            result = allowed and deadline < REQUESTS[step]
            if result:
                deadline = REQUESTS[step]
        elif step == "B.claim" and deadline == 11:
            token = result = 2
            deadline = 12
        elif (step, token) in (("B.complete", 2), ("A.complete", 1)):
            sent = result = True
        elif step == "after_send":
            result = False
        yield (
            step,
            {
                "result": result,
                "lease": [token, deadline],
                "remaining": 7,
                "receipt": 3,
                "sent": sent,
                "notifications": int(sent),
            },
        )


def replay(observer, a, b, order, mode):
    now = 10
    second = None
    for step, state in expected(order, mode):
        result = None
        if step == "initial":
            first = result = a.claim(now)
        elif step in REQUESTS:
            result = a.renew(first, now, REQUESTS[step], mode)
        elif step == "B.expire":
            now = 11
        elif step == "B.claim":
            second = result = b.claim(now)
        elif step == "B.complete" and second is not None:
            b.receive(True)
            result = b.finish(second, now, True)
        elif step == "A.complete" and second is None:
            a.receive(True)
            result = a.finish(first, now, True)
        elif step == "after_send":
            owner, token = (a, first) if second is None else (b, second)
            result = owner.renew(token, now, 15, mode)
        actual = {"result": result, "lease": observer.lease(), **observer.observe()}
        leases.check(order, mode, step, actual, state)


def races():
    pending = {"remaining": 7, "receipt": 3, "sent": False, "notifications": 0}
    yield "before_expiry", 10, {"result": [True, None], "lease": [1, 14], **pending}
    yield "at_expiry", 11, {"result": [False, 2], "lease": [2, 12], **pending}


def run(config, orders, connect):
    validate(orders)
    cases = [
        (f"{i}-{mode}", order, mode)
        for (i, order), mode in product(enumerate(orders), MODES)
    ]
    parallel = {step: (now, state) for step, now, state in races()}
    cases.extend((step, [], "parallel") for step in parallel)
    for event, order, mode in cases:
        with (
            connect(config, event, seed=True) as observer,
            connect(config, event) as a,
            connect(config, event) as b,
        ):
            if not observer.commit(3, True):
                raise AssertionError(event)
            if mode == "parallel":
                now, state = parallel[event]
                race(observer, a, b, event, now, state)
            else:
                replay(observer, a, b, order, mode)


def race(observer, a, b, step, now, state):
    token = a.claim(10)
    result = leases.compete(
        lambda: a.renew(token, now, 14, "guarded"), lambda: b.claim(now)
    )
    actual = {"result": result, "lease": observer.lease(), **observer.observe()}
    leases.check([], "parallel", step, actual, state)


def verify(directory):
    orders = json.loads((directory / "renewals.json").read_text())
    validate(orders)
    observations = (
        (order, mode, step, state)
        for order, mode in product(orders, MODES)
        for step, state in expected(order, mode)
    )
    parallel = (([], "parallel", step, state) for step, _, state in races())
    leases.verify_events(directory / "pg-renewals.jsonl", chain(observations, parallel))
    print(f"Verified {len(orders) * len(MODES)} renewal schedules and two races")
