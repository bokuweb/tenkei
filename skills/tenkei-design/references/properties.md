# Stateful property tests

Both examples check one rule. An order takes one unit at most once, and a refusal leaves the stock unchanged. Replace `Inventory` with your public API and the model with your contract.

## Generate values that can fail

Random values alone miss rules that depend on one value. In trials of both examples, a bug that affected only order ID 9 passed all ten runs. Once the small range included 9, the Node example caught it in all ten. There, a bug that needed a fourth unit also passed every run, because the generator stops at three.

- Use a small pool of IDs for retries and duplicates, and a wide range for everything else.
- Read the changed code for constants and limits. Generate each one and the values on both sides of it.
- Make sequences long enough to fill the largest limit, go past it and recover. If the real limit is too large, construct the code with a smaller one.
- Generate refused commands. Do not filter them out.

## Node

`states` makes the law fail when the generated cases never reach a listed result. `verify-laws` keeps `states` and `runs` in the manifest, so `--base` reports a later reduction. Each run uses the fixed seed and a fresh one.

```js
import { arbitrary as fc, differs, oracleProperty, pass } from "tenkei/oracles";
import { Inventory } from "./inventory.js";

const id = "inventory.commands";
// A few shared IDs make retries likely. The wide range finds rules that depend on the value.
const order = fc.record({ shared: fc.boolean(), near: fc.integer({ min: 1, max: 3 }), wide: fc.integer() })
  .map(({ shared, near, wide }) => shared ? near : wide, id => ({ shared: false, near: 1, wide: id }));
const command = fc.record({ op: fc.constantFrom("reserve", "reserve", "release"), id: order });

oracleProperty({
  id,
  law: {
    statement: "Each order takes one unit at most once and a refusal leaves the stock unchanged.",
    authority: "docs/orders.md",
    limits: "One caller, up to 3 units and 20 commands.",
  },
  owns: ["inventory.js"],
  histories: {
    arbitrary: fc.record({
      capacity: fc.integer({ min: 0, max: 3 }),
      commands: fc.array(command, { minLength: 1, maxLength: 20 }),
    }),
    runs: 200,
    fixedSeeds: [17],
    // The law fails if the generated cases never reach one of these.
    states: ["accepted", "replayed", "sold-out", "released", "missing"],
  },
  // Counts the accepted orders. The implementation subtracts from the stock.
  model({ capacity, commands }) {
    const held = [];
    return commands.map(({ op, id }) => {
      const known = held.includes(id);
      let status;
      if (op === "release") {
        status = known ? "released" : "missing";
        if (known) held.splice(held.indexOf(id), 1);
      } else {
        status = known ? "replayed" : held.length < capacity ? "accepted" : "sold-out";
        if (status === "accepted") held.push(id);
      }
      return { status, remaining: capacity - held.length };
    });
  },
  driver({ capacity, commands }, observe) {
    const inventory = new Inventory(capacity);
    for (const command of commands) observe("command", inventory.apply(command));
  },
  reached: (_, observations) => observations.map(({ value }) => value.status),
  // Compares after every command, so a later command cannot hide a wrong step.
  check(_, observations, expected) {
    for (const [step, want] of expected.entries()) {
      const wrong = differs("command", id, observations[step]?.value, want);
      if (wrong) return wrong;
    }
    return pass;
  },
  calibrations: [{
    name: "a retry takes another unit",
    law: id,
    corrupt(observations) {
      if (!observations.some(({ value }) => value.status === "replayed")) return undefined;
      return observations.map(entry => entry.value.status === "replayed"
        ? { ...entry, value: { ...entry.value, remaining: entry.value.remaining - 1 } } : entry);
    },
  }],
});
```

The built-in `arbitrary` has no `oneof`, so the example picks between two ranges with `map`. The second function passed to `map` lets a failure shrink. Use the same checkpoint name for every command. With the step number as the name, a shorter failing history counts as a different failure and shrinking stops early.

## Rust

Save this as an integration test with `proptest` as a development dependency. The last assertion does the job of `states`.

```rust
use std::{cell::RefCell, collections::BTreeMap};

use inventory::{Command, Inventory, Status};
use proptest::{
    collection::vec,
    prelude::*,
    test_runner::{Config, TestRunner},
};

const CASES: u32 = 256;

// A few shared IDs make retries likely. The wide range finds rules that depend on the value.
fn order() -> impl Strategy<Value = u32> {
    prop_oneof![1..=3u32, any::<u32>()]
}

fn command() -> impl Strategy<Value = Command> {
    prop_oneof![2 => order().prop_map(Command::Reserve), 1 => order().prop_map(Command::Release)]
}

// Counts the accepted orders. The implementation subtracts from the stock.
fn expect(held: &mut Vec<u32>, capacity: u32, command: Command) -> (Status, u32) {
    let status = match command {
        Command::Release(id) => match held.iter().position(|order| *order == id) {
            Some(index) => {
                held.remove(index);
                Status::Released
            }
            None => Status::Missing,
        },
        Command::Reserve(id) if held.contains(&id) => Status::Replayed,
        Command::Reserve(_) if held.len() == capacity as usize => Status::SoldOut,
        Command::Reserve(id) => {
            held.push(id);
            Status::Accepted
        }
    };
    (status, capacity - held.len() as u32)
}

#[test]
fn each_order_takes_one_unit_at_most_once() {
    let reached = RefCell::new(BTreeMap::<Status, u32>::new());
    let longest = RefCell::new(0);
    let mut runner = TestRunner::new(Config {
        cases: CASES,
        ..Config::with_source_file(file!())
    });
    runner
        .run(
            &(0..=3u32, vec(command(), 1..=20)),
            |(capacity, commands)| {
                let mut inventory = Inventory::new(capacity);
                let mut held = Vec::new();
                longest.replace_with(|length| (*length).max(commands.len()));
                for (step, command) in commands.into_iter().enumerate() {
                    let want = expect(&mut held, capacity, command);
                    // Compares after every command, so a later command cannot hide a wrong step.
                    prop_assert_eq!(
                        inventory.apply(command),
                        want,
                        "step {}: {:?}",
                        step,
                        command
                    );
                    *reached.borrow_mut().entry(want.0).or_default() += 1;
                }
                Ok(())
            },
        )
        .unwrap();

    let reached = reached.into_inner();
    println!(
        "{CASES} cases, longest {}, reached {reached:?}",
        longest.into_inner()
    );
    // The test fails if the generated cases never reach one of these.
    use Status::*;
    for status in [Accepted, Replayed, SoldOut, Released, Missing] {
        assert!(reached.contains_key(&status), "never reached {status:?}");
    }
}
```

Proptest picks a new seed for each run. Set `PROPTEST_RNG_SEED=17` in CI for a fixed one and run once without it. `with_source_file` saves each failure next to the test in a `.proptest-regressions` file. Commit that file with the fix. Run with `-- --nocapture` to read the counts.

To draw histories from a Quint model instead, pass the required counts to `tenkei::campaign::run_campaign`. It returns `InsufficientReach` when the histories fall short.
