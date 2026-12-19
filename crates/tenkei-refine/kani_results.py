import re

TRANSITIONS = {
    "reservation::initial_state": [],
    "reservation::one_step": [
        "consistent pre-state",
        "retry on available product",
        "duplicate takes priority",
        "sold out",
        "first sale",
        "last sale",
    ],
    "reservation::relation_equivalence": ["matching states", "mismatched states"],
    "billing::initial_state": [],
    "billing::one_step": [
        "consistent pre-state",
        "duplicate at capacity",
        "duplicate before insufficient",
        "insufficient at capacity",
        "drain balance",
        "zero charge",
    ],
    "billing::two_ids_and_retry": [
        "rejected ID can be retried",
        "duplicate takes precedence",
        "identical retry",
        "changed affordable retry",
        "second ID drains balance",
    ],
}

COVER = re.compile(
    r"^Check \d+: (.+\.cover\.\d+)\n"
    r'\s*- Status: (\w+)\n\s*- Description: "(.+)"$',
    re.MULTILINE,
)


def classify(log: str, returncode: int, required: dict[str, list[str]]) -> dict:
    log = re.sub(r"\x1b\[[\d;]*m", "", log)
    failures = re.findall(r"^Failed Checks: (.+)$", log, re.MULTILINE)
    sections = re.split(r"^Checking harness (.+)\.\.\.$", log, flags=re.MULTILINE)
    harnesses = {}
    count = len(required)
    complete = bool(count) and len(sections) == 1 + count * 2
    for name, body in zip(sections[1::2], sections[2::2], strict=True):
        covers = COVER.findall(body)
        labels = [label for _, status, label in covers if status == "SATISFIED"]
        harnesses[name] = labels
        n = len(labels)
        summaries = re.findall(
            r"^ \*\* (.+ cover properties satisfied.*)$", body, re.MULTILINE
        )
        complete &= (
            name in required
            and sorted(labels) == sorted(required[name])
            and n == len(covers) == len({prop for prop, _, _ in covers})
            and summaries == ([f"{n} of {n} cover properties satisfied"] if n else [])
            and re.search(
                r"^SUMMARY:\n \*\* 0 of [1-9]\d* failed(?: \(\d+ unreachable\))?$",
                body,
                re.MULTILINE,
            )
            is not None
            and re.findall(r"^VERIFICATION:- (.+)$", body, re.MULTILINE)
            == ["SUCCESSFUL"]
        )

    summary = f"Complete - {count} successfully verified harnesses, 0 failures, {count} total."
    if "CBMC timed out" in log:
        status = "timeout"
    elif "unwinding failures" in log or any(
        "unwinding assertion" in f for f in failures
    ):
        status = "incomplete"
    elif returncode == 1 and failures and "VERIFICATION:- FAILED" in log:
        status = "counterexample"
    elif returncode or failures:
        status = "error"
    elif (
        complete
        and harnesses.keys() == required.keys()
        and re.findall(r"^Complete - .+$", log, re.MULTILINE) == [summary]
    ):
        status = "verified"
    else:
        status = "incomplete"
    return {"status": status, "harnesses": harnesses, "failures": failures}
