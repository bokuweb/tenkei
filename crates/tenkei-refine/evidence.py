import json
import os
import re
import subprocess
import sys
from pathlib import Path

from kani_results import TRANSITIONS, classify


def native(work):
    required = [
        "optional_ids_must_be_unique",
        "exact_keys_and_values",
        "tests::rejected_id_can_retry_and_paid_id_cannot_charge_twice",
        "reservation::four_requests",
    ]
    log = work / "native.log"
    with log.open("w") as output:
        for crate in ("core", "checks"):
            command = [
                "cargo",
                "test",
                "--locked",
                "--manifest-path",
                work / crate / "Cargo.toml",
            ]
            if crate == "checks":
                command.append("--lib")
            result = subprocess.run(
                command, check=False, stdout=output, stderr=subprocess.STDOUT
            )
            if result.returncode:
                break
    tests = re.findall(r"^test (.+) \.\.\. ok$", log.read_text(), re.MULTILINE)
    status = "passed" if sorted(tests) == sorted(required) else "incomplete"
    if result.returncode:
        status = "error"
    return {
        "required": required,
        "tests": tests,
        "status": status,
        "passed": status == "passed",
        "returncode": result.returncode,
    }


def model_bounds(work, history):
    source = (work / ("history.rs" if history else "reserve.rs")).read_text()
    capacity = int(re.search(r"const CAPACITY: usize = (\d+);", source)[1])
    if history:
        requests = int(re.search(r"const REQUESTS: usize = (\d+);", source)[1])
        unwind = int(re.search(r"kani::unwind\((\d+)\)", source)[1])
        if requests != 8 or unwind != 18:
            raise ValueError("unexpected history bounds")
    else:
        fixtures = work / "fixtures"
        billing = (fixtures / "charge_refinement.rs").read_text()
        models = (
            billing
            + (fixtures / "relation.rs").read_text()
            + (fixtures / "reservation_refinement.rs").read_text()
        )
        limits = re.findall(r"(?:unwind: |kani::unwind\()(\d+)", models)
        if (
            limits != ["4"] * 4
            or "type State = Account<HashSet<u64, 2>>;" not in billing
        ):
            raise ValueError("unexpected transition bounds")
        requests, unwind = None, 4
    if capacity != 2:
        raise ValueError("unexpected collection capacity")
    return {"capacity": capacity, "unwind": unwind, "requests": requests}


def verify(work, fork, case, harness, expected):
    history = case == "history"
    required = TRANSITIONS
    budget = int(os.environ.get("KANI_TIMEOUT_SECONDS", "120"))
    if budget < 1:
        raise ValueError("expected positive KANI_TIMEOUT_SECONDS")
    if history:
        required = {"reservations": ["duplicate", "sold out"]}
        command = [fork / "scripts/kani", work / "history.rs"]
    else:
        command = [
            fork / "scripts/cargo-kani",
            "kani",
            "--manifest-path",
            work / "checks/Cargo.toml",
            "--lib",
        ]
        if harness:
            required = {harness: TRANSITIONS[harness]}
        command.append("--exact")
        for name in required:
            command.extend(["--harness", name])
    command.extend(
        [
            "--output-format",
            "regular",
            "-Z",
            "unstable-options",
            "--harness-timeout",
            f"{budget}s",
        ]
    )
    bounds = model_bounds(work, history)
    log = work / f"{case}.log"
    with log.open("w") as output:
        result = subprocess.run(
            command, check=False, stdout=output, stderr=subprocess.STDOUT
        )
    report = classify(log.read_text(), result.returncode, required)
    passed = report["status"] == "verified"
    if expected:
        passed = (
            report["status"] == "counterexample"
            and list(report["harnesses"]) == [harness]
            and any(expected in failure for failure in report["failures"])
        )
    return {
        **bounds,
        "timeout_seconds": budget,
        "required": required,
        "expected_failure": expected or None,
        "passed": passed,
        "returncode": result.returncode,
        **report,
    }


def run(work, fork, case, harness, expected):
    row = {
        "case": case,
        "commit": os.environ["TENKEI_COMMIT"],
        "kani_commit": os.environ["KANI_COMMIT"],
    }
    try:
        row.update(
            native(work)
            if case == "native"
            else verify(work, fork, case, harness, expected)
        )
    except (OSError, ValueError, TypeError) as error:
        row.update(status="error", passed=False, error=str(error))
    with (work / "results.jsonl").open("a") as output:
        print(json.dumps(row), file=output)
    print(f"{case} {row['status']} {work}/{case}.log", flush=True)
    if not row["passed"]:
        print(row, file=sys.stderr)
        raise SystemExit(1)


if __name__ == "__main__":
    run(Path(sys.argv[1]), Path(sys.argv[2]), *sys.argv[3:])
