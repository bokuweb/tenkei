---
name: tenkei-design
description: Write or repair a Tenkei oracle, its driver, history generator, observations or mutation controls. Use when implementing an agreed behavior in a Rust or Vitest test.
---

# Turn a contract into a check

Write the rule as a claim about a sequence, including its authority, preconditions and limits. Choose what would disprove it. Keep the model independent of the implementation. If the application subtracts inventory, a model can count accepted orders against the initial capacity.

## Choose the evidence

| Question | Test to build |
| --- | --- |
| Can a customer buy the last unit twice? | Reset with one unit, reserve twice and check both responses and quantities. |
| Does rejection leave state intact? | Follow a rejected attempt with a valid request that exposes any hidden write. |
| Does a retry cause two external writes? | Observe the effect count or request log as well as the final response. |

Use public operations. Allocate fresh state per history. A reset command initializes the first observation. Record checkpoints immediately, copying mutable results before later commands can change them. Preserve missing fields, explicit nulls and ordering where the contract distinguishes them.

## Bind the model

For Vitest with a generated stock fixture, this minimal registration assumes paths relative to the package root and a driver whose `start` command resets state.

```ts
import { oracleProperty, quintChecks } from "tenkei/oracles";
import drive from "./stock/driver.js";

const id = "stock.no_oversell";
const { checks } = await quintChecks({
  id,
  source: { spec: "stock/stock.qnt", test: "reserveTest" },
  createDriver: () => drive,
});
oracleProperty({
  ...checks,
  id,
  owns: ["stock/driver.js"],
  law: {
    statement: "Only the first reservation succeeds.",
    authority: "stock/stock.qnt",
    limits: "One unit and two attempts.",
  },
});
```

For a stateful app replace the factory with one that constructs a new instance. In Rust, decode the ITF with `tenkei::read_trace`, execute the command sequence and pass the actual observations to `tenkei::compare`. Keep expectations outside the driver.

## Demonstrate sensitivity

Run the passing case first. Change one behavior in a disposable implementation, such as returning success without updating inventory. Verify the specific law, checkpoint and field that fail. Restore the implementation and run again. If a mutation survives, distinguish unreachable input, unchanged observable behavior and a missing assertion. Extend the history or observation that addresses the cause. Keep the before/after trace and state what remains untested.
