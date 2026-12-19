import unittest

from kani_results import classify

REQUIRED = {"reservation::one_step": ["sold out"], "billing::one_step": ["zero charge"]}


def report(name, label):
    return f"""Checking harness {name}...
Check 7: {name}.cover.1
    - Status: SATISFIED
    - Description: "{label}"

SUMMARY:
 ** 0 of 6 failed (2 unreachable)
 ** 1 of 1 cover properties satisfied

VERIFICATION:- SUCCESSFUL
"""


PASS = (
    report("reservation::one_step", "sold out")
    + report("billing::one_step", "zero charge")
    + "Manual Harness Summary:\nComplete - 2 successfully verified harnesses, 0 failures, 2 total.\n"
)


class KaniResults(unittest.TestCase):
    def test_named_coverage(self):
        self.assertEqual(
            classify(PASS, 0, REQUIRED),
            {"status": "verified", "harnesses": REQUIRED, "failures": []},
        )

    def test_incomplete_coverage(self):
        for log in [
            PASS.replace("sold out", "zero charge"),
            PASS.replace("sold out", "other")
            .replace("zero charge", "sold out")
            .replace("other", "zero charge"),
            PASS.replace("SATISFIED", "UNREACHABLE"),
            PASS.replace("SATISFIED", "UNDETERMINED"),
            PASS.replace("1 of 1", "1 of 2"),
            PASS.replace("billing", "reservation"),
            PASS.replace("SUMMARY:", ""),
            PASS.replace("2 unreachable", "2 undetermined"),
            PASS.replace("0 of 6 failed", "1 of 6 failed"),
            PASS.replace("0 failures", "1 failures"),
            PASS.split("Complete -")[0],
            PASS + PASS,
            "",
        ]:
            with self.subTest(log=log):
                self.assertEqual(classify(log, 0, REQUIRED)["status"], "incomplete")

    def test_failed_check(self):
        log = 'Failed Checks: "post-states disagree"\nVERIFICATION:- FAILED\n'
        result = classify(log, 1, REQUIRED)
        self.assertEqual(result["status"], "counterexample")
        self.assertEqual(result["failures"], ['"post-states disagree"'])

    def test_inconclusive(self):
        for log, code, status in [
            ("VERIFICATION:- FAILED\nCBMC timed out.", 1, "timeout"),
            (
                "Failed Checks: unwinding assertion loop 0\nVERIFICATION:- FAILED",
                1,
                "incomplete",
            ),
            ("CBMC failed\nVERIFICATION:- FAILED", 1, "error"),
            (PASS, 2, "error"),
        ]:
            with self.subTest(log=log):
                self.assertEqual(classify(log, code, REQUIRED)["status"], status)
