---
name: tenkei-review
description: Review a Tenkei oracle, specification, driver, production diff or proof for missed violations and overstated guarantees. Use for an independent review before findings have been supplied.
---

# Review a Tenkei check

Read the changed contract and the public operation first. Reconstruct one expected observation by hand from the requirement. Follow it from Quint through the ITF, driver and comparator. If a shared helper supplies both answers, find an independent source of truth.

Prioritize challenges that could make a broken implementation pass.

- **State**. Replay the same history twice in fresh processes or with fresh drivers. Try a rejected action followed by a valid action. Look for hidden writes and shared mutable observations.
- **Reachability**. Check that a history reaches each promised boundary. Inspect reset, IDs, equality cases and cancellation. Compare a deliberate fault with the expected checkpoint. A timeout or crash does not demonstrate a semantic mismatch.
- **Mutation evidence**. Inspect `results.json` for the baseline file, owned paths, excluded or nondeterministic cases, provisional runs and the law attached to each detection. Separate work-bound failures from semantic checks. In Tenkei, `npm run oracle:check` repeats the gap run at seed 42.
- **Replay**. Inspect drift, unused events and unsupported inputs. Repeat offline with the original fixture unavailable when safe. A saved ITF only supplies expectations for its original history.
- **Proof scope**. Compare selected roots, exclusions, features, harness assumptions, bounds and receipt status with the claim. A correct Boolean can hide a missing write. Check the affected field or exact delta when the contract requires it.

Report findings by impact. Include file and line, smallest triggering history, expected and observed behavior, and the missing check. Distinguish reproduced failures from hypotheses. If no defect was found, state the cases actually challenged and residual uncertainty. Keep a review read-only unless changes were requested.
