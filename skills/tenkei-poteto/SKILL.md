---
name: tenkei-poteto
description: Use with pstack poteto-mode for Tenkei verification of stateful features, bug fixes and refactors involving retries, ordering, replay or state transitions. Skip for prose, styling and unrelated edits.
---

# Verify one behavior in poteto-mode

Use this inside poteto-mode's existing work and "Prove It Works" steps. Leave orchestration and model selection to pstack. If invoked alone, perform the same check directly.

## Before editing

Identify one user-visible rule from the request, spec or existing tests. Pick a short sequence that distinguishes a correct implementation from a plausible bug. For example, retry a reservation with the same ID, then try a different ID. Check the returned IDs and the number of reservations. A final stock count alone can hide duplicate effects.

Find the nearest existing driver and focused test command. Use fresh, isolated resources per run. Check for external effects even on replay. If another worker already owns verification, include the rule, sequence, expected observations and command in its brief.

## Choose the first check

Start with the check that answers the question fastest. At verification time, complete the remaining layers of [Tenkei mode](../tenkei-mode/SKILL.md).

- Saved failing history or recording → [replay](../tenkei-replay/SKILL.md). Preserve the original input and first divergence.
- Existing oracle → run its focused test against the changed implementation. For missing observations or a new rule, use [design](../tenkei-design/SKILL.md). Keep expectations independent of the driver.
- Unclear contract → [explore](../tenkei-explore/SKILL.md) two contrasting histories. Label inferred behavior as a hypothesis.
- If ordering across many histories is the question, use [Quint](../tenkei-quint/SKILL.md) and replay relevant traces against the implementation. For an explicit Rust proof claim use [prove](../tenkei-prove/SKILL.md).

If Tenkei is unavailable, exercise the same sequence through the project's tests and identify the missing coverage. A stock demo only checks the demo.

## Close the loop

For a fix, reproduce the failure before editing when possible. Rerun the same history after the fix and keep a regression test when in scope. For a refactor, compare observations before and after. For new behavior, include a boundary case that would expose an incorrect implementation. If a check unexpectedly passes, inspect the driver and observations before changing the expectation.

Test mutants of the changed production lines and read every survivor, following [Tenkei mode](../tenkei-mode/SKILL.md#mutation-testing). Add a test when a survivor changes behavior.

Fold the evidence into the existing report. Give the rule, runnable command or replay input, decisive observation and limits. Distinguish a single replay, sampled histories, exhaustive bounded checks and proofs. State any missing baseline or blocked run.
