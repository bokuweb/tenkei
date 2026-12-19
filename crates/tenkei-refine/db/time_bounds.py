# /// script
# requires-python = ">=3.12,<3.13"
# dependencies = ["z3-solver==4.15.4.0"]
# ///

import json


def window(sample, error, delay):
    return sample - error, sample + error + delay


def main():
    import z3

    t, deadline, offset, lag, error, delay = z3.Ints(
        "t deadline offset lag error delay"
    )
    lower, upper = window(t + offset, error, delay)
    write = t + lag
    threshold = deadline + 2 * error
    new_deadline = lower + 2 * error + delay + 1

    clock_ok = z3.And(-error <= offset, offset <= error)
    lag_ok = z3.And(0 <= lag, lag <= delay)
    bounded = z3.And(clock_ok, lag_ok)
    early = z3.And(lower >= deadline, write < deadline)
    late = z3.And(upper < deadline, write >= deadline)
    results = {}

    def check(name, expected, *conditions):
        solver = z3.Solver()
        solver.add(error >= 0, delay >= 0, *conditions)
        result = solver.check()
        if result != expected:
            raise RuntimeError(f"{name}: expected {expected}, got {result}")
        results[name] = str(result)

    check("early_takeover", z3.unsat, bounded, early)
    check("late_write", z3.unsat, bounded, late)
    check("blocked_takeover", z3.unsat, bounded, t >= threshold, lower < deadline)
    check(
        "expired_on_claim", z3.unsat, bounded, lower >= deadline, new_deadline <= write
    )
    check("fast_clock", z3.sat, offset == error + 1, lag_ok, early)
    check("excess_lag", z3.sat, clock_ok, lag == delay + 1, late)
    check(
        "tight_threshold",
        z3.sat,
        bounded,
        error >= 1,
        t == threshold - 1,
        lower < deadline,
    )
    print(json.dumps(results))


if __name__ == "__main__":
    main()
