import io
import json
import unittest

from check_shift import check

RACE = ["A.read", "B.read", "A.commit", "B.commit"]


def saved_race():
    return {
        "order": RACE,
        "guarded": True,
        "violation": False,
        "trace": [
            {"step": None, "outcome": None, "state": ["A", "B"]},
            {
                "step": "A.read",
                "outcome": {"allowed": True, "status": 200},
                "state": ["A", "B"],
            },
            {
                "step": "B.read",
                "outcome": {"allowed": True, "status": 200},
                "state": ["A", "B"],
            },
            {
                "step": "A.commit",
                "outcome": {"left": True, "status": 200},
                "state": ["B"],
            },
            {
                "step": "B.commit",
                "outcome": {"left": False, "status": 409},
                "state": ["B"],
            },
        ],
    }


class ShiftReplay(unittest.TestCase):
    def test_stale_permission_cannot_remove_the_last_doctor(self):
        output = io.StringIO()
        check([saved_race()], output, replay=True)
        self.assertEqual(json.loads(output.getvalue()), saved_race())

    def test_reject_drift_even_if_final_roster_matches(self):
        for index, change in [
            (4, {"outcome": {"status": 200, "left": True}}),
            (3, {"state": ["A"]}),
            (1, {"outcome": {"status": 200, "allowed": 1}}),
        ]:
            with self.subTest(change=change):
                row = saved_race()
                row["trace"][index].update(change)
                with self.assertRaisesRegex(ValueError, f"Step {index} "):
                    check([row], io.StringIO(), replay=True)

    def test_invalid_replay(self):
        for rows in [
            [],
            [saved_race()] * 2,
            [dict(saved_race(), guarded="false")],
            [dict(saved_race(), order=RACE[::-1])],
        ]:
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                check(rows, io.StringIO(), replay=True)
