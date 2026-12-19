import sqlite3
import unittest

from db_replay import InvariantViolation, verify_schedule
from sqlite_shift import replay


class ReplayTests(unittest.TestCase):
    def test_stale_departures(self):
        order = ["A.read", "B.read", "A.commit", "B.commit"]
        with self.assertRaises(InvariantViolation) as failure:
            replay(order, guarded=False)
        self.assertEqual(failure.exception.order, tuple(order))
        self.assertEqual(failure.exception.trace[-1].state, [])
        protected = replay(order, guarded=True)
        self.assertEqual(protected[-1].state, ["B"])
        self.assertEqual(protected[-1].outcome, 0)

    def test_stop_before_repair_and_keep_snapshots(self):
        state = [1]
        with self.assertRaises(InvariantViolation) as failure:
            verify_schedule(
                ["delete", "repair"],
                {"delete": state.pop, "repair": lambda: state.append(1)},
                read=lambda: state,
                invariant=lambda event: bool(event.state),
            )
        self.assertEqual(state, [])
        self.assertEqual([e.state for e in failure.exception.trace], [[1], []])

    def test_invalid_schedule_and_initial_state_do_not_write(self):
        writes = []
        for order, error in [
            ([], ValueError),
            (["write", "unknown"], ValueError),
            (["write"], InvariantViolation),
        ]:
            with self.assertRaises(error):
                verify_schedule(
                    order,
                    {"write": lambda: writes.append(1)},
                    read=lambda: 0,
                    invariant=lambda event: False,
                )
        self.assertEqual(writes, [])

    def test_read_error_is_not_a_violation(self):
        def read():
            raise sqlite3.OperationalError("unavailable")

        with self.assertRaises(sqlite3.OperationalError):
            verify_schedule(
                ["write"], {"write": lambda: None}, read=read, invariant=lambda _: True
            )
