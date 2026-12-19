"""Check an application's committed state at each step of one schedule."""

from collections.abc import Callable, Mapping, Sequence
from copy import deepcopy
from dataclasses import dataclass
from typing import Generic, TypeVar

State = TypeVar("State")


@dataclass(frozen=True)
class Observation(Generic[State]):
    step: str | None
    outcome: object
    state: State


class InvariantViolation(AssertionError):
    def __init__(self, order, trace):
        self.order = order
        self.trace = trace
        last = trace[-1]
        super().__init__(
            f"Invariant failed after {last.step or 'initial read'}: {last.state!r}"
        )


def verify_schedule(
    order: Sequence[str],
    operations: Mapping[str, Callable[[], object]],
    *,
    read: Callable[[], State],
    invariant: Callable[[Observation[State]], bool],
) -> list[Observation[State]]:
    """Check the initial state and every operation, stopping at the first violation."""
    if not isinstance(order, Sequence) or isinstance(order, str) or not order:
        raise ValueError("Expected a nonempty sequence of step names")
    schedule = tuple(order)
    actions = []
    for step in schedule:
        if not isinstance(step, str) or not step or not callable(operations.get(step)):
            raise ValueError(f"Unknown step {step!r}")
        actions.append(operations[step])

    trace = []

    def check(step, outcome):
        observation = deepcopy(Observation(step, outcome, read()))
        trace.append(observation)
        valid = invariant(observation)
        if not isinstance(valid, bool):
            raise TypeError("The invariant must return a boolean")
        if not valid:
            raise InvariantViolation(schedule, trace)

    check(None, None)
    for step, run in zip(schedule, actions, strict=True):
        check(step, run())
    return trace
