---
name: tenkei-evaluate-review
description: Triage existing Tenkei or oracle review findings, reproduce claims on the original implementation, and verify requested fixes. Use when feedback already exists.
---

# Evaluate review findings

Give each finding a stable ID. Preserve its source, claimed law, affected code and reproduction details. Related findings can share a test. Keep an entry for every claim, including disputed ones.

| Finding | Required evidence |
| --- | --- |
| Application defect | A public history breaks a documented rule on unchanged production code. |
| Weak check | A deliberately wrong implementation passes, then fails after strengthening the oracle. |
| Bad expectation | A contract or independent model contradicts the recorded expectation. |
| Replay defect | A fixed history with a known input tape diverges, leaks live I/O or consumes the wrong events. |
| Proof overclaim | The receipt, assumptions or selected harness omit the case in the claim. |

Re-run the original case with its seed, build features and runtime. Keep the first failing checkpoint. Record setup errors separately. If the intended rule is unclear, preserve the reproducer and explain which decision is missing. A green suite alone cannot refute a specific report.

When fixes are requested, first make the failure visible on the old implementation. Add a neighboring case that would catch a special-case patch. For example, test both the last unit and a larger stock count when an update subtracts too much. Then apply the smallest fix, replay the same histories and run affected mutation or proof checks. Preserve the original trace when correcting the model and explain the changed expectation.

Return one row per ID with disposition, evidence, change and remaining uncertainty. Mark unresolved cases explicitly. Editing code or reading review threads does not authorize posting replies or resolving remote threads.
