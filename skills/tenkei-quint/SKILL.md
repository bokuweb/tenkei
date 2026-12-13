---
name: tenkei-quint
description: Model state transitions for Tenkei in Quint, generate ITF histories, run bounded Apalache checks and interpret counterexamples. Use when changing the model or exploring new histories.
---

# Model and check a transition

Give each state a `command` and an `observation`. Initialize both with a reset. An action records its input and the response after the action. Encode refusals as observable transitions when callers can make invalid requests. A guard that disables all invalid commands can hide the behavior being tested.

For a last-unit rule, try the following independent scenario in a new `stock.qnt`.

```quint
module stock {
  var command: str
  var observation: { accepted: bool, remaining: int }
  action init = all {
    command' = "start",
    observation' = { accepted: true, remaining: 1 },
  }
  action step = all {
    command' = "reserve",
    observation' = if (observation.remaining > 0)
      { accepted: true, remaining: observation.remaining - 1 }
    else { accepted: false, remaining: 0 },
  }
  val safe = observation.remaining >= 0
  run reserveTest = init.then(step).then(step)
    .expect(observation == { accepted: false, remaining: 0 })
}
```

Generate a fresh ITF in a scratch directory using Quint 0.33.1.

```sh
quint test stock.qnt --match='^reserveTest$' --seed=1 --out-itf=stock.itf.json
```

Check the three observations including reset. Keep keys stable, use JavaScript-safe integers and project unordered sets or maps to deterministically ordered lists. Replay against a driver that only receives commands. When shrinking, regenerate the expected observations for every candidate and retain the same failure class.

For a bounded invariant check, run the native CLI with Quint and the Apalache prerequisites available.

```sh
tenkei verify stock.qnt --invariant safe --max-steps 3
```

Record the module, invariant, bounds, seed and tool versions. A verified `safe` only establishes nonnegative stock within the explored bound. It cannot detect a false success that leaves stock at zero. Keep the scenario assertion too. On `violated`, extract the `counterexample` value when present. Preserve the original report and inspect whether the trace has the fields needed for replay before calling the driver. A model violation requires a separate app replay to establish an application failure.

## Check the generated Oracles project

The `tenkei init` starter counts sales independently of remaining stock. Set `TENKEI_NATIVE` to the absolute native CLI path, install Java 21 and run `npm run --silent verify:model >model.json`. Check the bound of three `reserve` transitions. In a scratch copy, make the sold-out branch report success without changing stock. Require exit 1 and a violated `noOversell` report. Run `./node_modules/.bin/tenkei replay-counterexample stock.no_oversell model.json driver.js` on that same report. The correct driver diverges at step 2 on `/accepted`. A matching driver also accepts the invalid sale. Record the model verdict separately from the replay result.

For other models, use the complete verification report and repeat `--unit-path` before the law for model-declared unit fields. If the report lacks a counterexample, stop before application replay. After fixing the model, repeat the bounded check and the Oracles test. Use `npm run verify` with Anneal available to check the Rust policy too. Report the receipt scope and model bound separately.

## Compare the implementation across histories

In Rust, pass histories from `tenkei::read_trace` or `tenkei::quint::run_test_file` to `tenkei::conformance::replay`. Supply required reference histories and a fresh driver factory, then assert `report.passed()`. For an external executable use the native `tenkei conform stock.no_oversell --trace stock.itf.json -- ./driver`. Each process receives a command array and emits an observation array.

In the generated Node project start with `npm run conform`. Use `tenkei conform stock.no_oversell driver.js --spec stock.qnt --step reserve --samples 4 --max-steps 3 --seed 42 --invariant noOversell` to replay a violation automatically or sample the checked model. A reproduced violation still fails. Preserve the first divergent command, step, path and any driver error. Isolate each history with a fresh driver or an explicit reset.

For deterministic, always enabled actions, use `--spec inventory.qnt --main inventory --action reserve --action release --max-steps 3` to enumerate orders. Keep the bound explicit. Use repeated `--trace` for saved histories and `--reference` for required observations and edges. Report missing and unexpected states and transitions alongside history counts. Limit conclusions to observable values, chosen actions and bounds. Require `conformance` in verify-laws for replay evidence and `quint` separately for model checking.
