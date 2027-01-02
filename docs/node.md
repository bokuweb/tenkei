# Tenkei for Node.js and browsers

The npm package runs Tenkei's Rust engine through WebAssembly. Use Node.js 24 or later. The starter uses the Node test runner and needs no extra packages. For native Cargo projects see the [Rust quickstart](../README.md#start-a-rust-project).

If Node.js runs out of work before a CLI command finishes, Tenkei exits with code 2. For example, a driver can return a promise that never resolves without scheduling any work. An unfinished capture discards its own incomplete file. Check the exit code before consuming a recording or a report. Use a separate timeout for a driver that keeps the event loop busy.

When you use `once(port, "message")` for the last reply from a Worker, Node.js can unref the port after delivering the reply. If the driver still needs the peer’s `close` event, call `port.ref()` after that reply and await the close notification. The peer must close its port.

## Start a Tenkei project

Start in an empty directory with the local archive. To build it from source, see [Build and test](../README.md#build-and-test). The generated project has one development dependency, Tenkei.

```sh
npm init -y
npm install --save-dev ./tenkei-0.1.0.tgz
./node_modules/.bin/tenkei init orders
cd orders
npm install --save-dev ../tenkei-0.1.0.tgz
npm run verify:oracles
npm run replay
```

The stock example includes a saved [Quint](https://quint-lang.org/) history in ITF format. The default checks run offline. Expect `verified 2 steps (stock.no_oversell)` from replay. In `driver.js`, change `remaining > 0` to `remaining >= 0` and run replay again. Expect a mismatch at step 2 on `/accepted` with expected `false` and actual `true`. Restore the driver before continuing.

Open [the test](../npm/template/oracles/stock.oracle.test.js). The first law runs the Quint reservation history through `driver.js`. The second uses Tenkei’s seeded string generator to produce unknown commands and checks that rejecting one preserves the last item.

Use `npm run verify:oracles` for a repeatable decision in CI or an agent loop. It clears replay selectors, checks JS and TS syntax and law rules in Wasm, runs the laws with seed 42 and checks fresh mutations with the same seed. It rejects provisional results, exclusions, nondeterminism, an empty mutation set and mutations without a detecting law. Inspect `gaps/summary.md` and `gaps/results.json`. Keep [laws.json](../npm/template/oracles/laws.json) under version control.

### Repeat a prefix of a campaign

Use `oracleProperty({ ...options, repeatFirst: 3 })` to run each of the first three visited histories twice. The default is 1. Use a positive safe integer. Fixed and constructed histories count toward this limit. Reset external state on each driver invocation. Tenkei compares the plan, observations, model result, reached states and failure.

Strict verification repeats every history. Path replay still runs once. To reproduce nondeterminism, rerun the campaign with the same seed and repeat setting.

### Protect the reviewed laws in CI

Run the same command locally and on a pull request. Fetch the destination commit first. In CI, replace `origin/main` with the pull request's base SHA.

```sh
./node_modules/.bin/tenkei verify-laws --strict --gaps --base origin/main \
  --report verification.json
```

Tenkei checks that registered laws finish and match the manifest. The comparison includes observed checkpoint names, required states, calibrations, owned files, history budgets and the digest of a Quint authority. Strict mode runs each history twice in each of two fresh test processes. It compares generated inputs, plans, expectations and observations and reports the first difference. Drivers must reset their state and isolate side effects.

Run `tenkei verify-laws --update` to write a candidate manifest from passing tests. Review the diff. If someone lowers the run count and edits the manifest in the same PR, `--base` still rejects the change. It also checks for modified or deleted regression files. A reviewed exception requires `--approve <digest>` for that exact comparison. Supply it from a maintainer-controlled workflow. A digest identifies the change. Access controls determine who can approve it. This repository uses the GitHub Actions variable `TENKEI_APPROVED_CHANGE`. On initial adoption, review and commit the manifest before enabling base comparison.

For Quint histories, Tenkei stores sorted `conformance.stateIds`, `conformance.transitionIds` and `conformance.historyIds` in `laws.json`. They identify distinct observations, transitions and complete sequences of commands and expected observations. Changing the order or number of retries within a sequence changes its ID. Independent histories may run in any order. Replacing a command can remove a required edge even when both counts stay the same. The baseline diff lists removed IDs in `before` and new IDs in `after`. Additions alone preserve the coverage requirement. Other changes, such as a new specification digest, still need review.

To upgrade a manifest without history IDs, run `verify-laws --strict --update` on the reviewed revision before editing the histories. Review the new IDs with their source traces and commit the manifest. An older manifest cannot establish the original order of operations. The baseline check accepts the first set of IDs when counts are preserved. Dropping the IDs later requires approval.

The [report schema](../npm/verification.schema.json) distinguishes passed, failed and unexecuted checks. Use `--json` for stdout, `--previous last.json` to compare sections and `--require kani` to fail if the run produced no Kani evidence. With `--strict`, both executions must produce the same Rust proof records for each test file. Completion order can vary, but missing or repeated records matter. With `--full`, only records from the dedicated proof run satisfy backend requirements. The report retains proof subjects and model bounds. A passing run only covers the requested checks. Review changes to assertions, generators and test infrastructure separately. Matching metadata cannot establish semantic equivalence.

### Keep a counterexample after the generator changes

`verify-laws` saves the original and reduced JSON input, property, file and failure witness under `.tenkei/cases/`. Review the contents for sensitive data. Set `case_file` to the path printed on failure.

```sh
./node_modules/.bin/tenkei replay-case "$case_file"
./node_modules/.bin/tenkei promote "$case_file"
npm run verify:oracles
```

Promotion deduplicates the reduced input and witness in `regressions/`. Commit that file with the fix. Future runs pass the saved input directly to the property. Exit 1 from `replay-case` means the original failure reproduced, 0 means the input now passes, and 2 indicates a different failure or invalid replay. The Rust reader `tenkei::verification::RegressionCase::parse` and the Wasm binding `parseRegressionCase` expose the same data. Each runtime needs a compatible driver for the input. External effects require a separate recording.

Use `npm test` to explore fresh inputs. The raw command `npm run gaps -- --seed 42` can exit successfully with surviving mutations. The stricter `npm run verify:oracles` fails on any gap.

Replay a generated input by its property, seed, path and unit. For a real failure, copy those values from its replay line.

```sh
ORACLE_SEED=42 ORACLE_PATH=0 ORACLE_PROPERTY=stock.unknown \
  ORACLE_UNIT='random seed: generated' npm run oracle:replay
```

If the original or reduced input contains shared references, cycles or enumerable accessors, Tenkei skips saving the JSON case. JSON loses object identity and can evaluate a getter again. Replay with the reported seed and path using the same generator. `--expect-case` rejects a regenerated input with any of these features before calling the driver. This includes a getter that returns a primitive.

To check that a seed and path still select the saved input, use the original replay variables with `tenkei oracle-replay --expect-case "$case_file" stock.oracle.test.js`. The file, property ID and generated input must match the saved file, property and reduced input before the driver runs. The test module and generator still run. With Vitest, set `TENKEI_EXPECT_CASE` to the case path alongside the replay variables.

Use `tenkei oracle-replay --root <test-file>` with a `random seed: generated` shrink path to run the original input once. For example, `1:1:3` selects `1`. Keep the same seed and generator. Use this option on its own, without `--siblings` or `--expect-case`.

A replay normally runs one input. For a shrunk `fastCheckCampaign` path in the `random seed: generated` unit, use `tenkei oracle-replay --siblings 1 <test-file>` to try one more candidate under the same parent if the selected input passes. Vitest accepts `TENKEI_REPLAY_SIBLINGS=1`. Isolate writes because every candidate runs the driver. The first failure stops exploration and prints its own replay path. Omit the option when replaying that failure or checking a saved case.

When a bounded search passes and another candidate exists, the CLI prints the next path. Keep the generator, seed, property and unit unchanged and replace the path to continue. Tenkei samples one extra candidate to check availability without running the driver for that candidate. This resumes input selection only. It does not restore application state.

To reproduce an I/O-dependent failure, run `npm run test:record` in the generated project. A Quint observation mismatch or driver exception writes a private JSON recording to `.tenkei/failures/`. Run `./node_modules/.bin/tenkei offline <recording.json> driver.js` before and after the fix. See [capture options](#record-a-failing-quint-history).

### Check the model and replay a counterexample

The generated `stock.qnt` counts accepted reservations in `sold`. Its `noOversell` invariant requires at most one sale, nonnegative stock and a total of one sale plus remaining stock. This catches a false success even if the stock counter stays at zero.

To run the current specification, put Quint 0.33.1 on PATH and run `npm run test:quint`. The default `npm test` reads the checked-in trace. The full `npm run verify` regenerates histories from the specification.

Build the native CLI with `cargo build --locked --bin tenkei` in the Tenkei checkout. Use Java 21 for Apalache. The first check may download Apalache. From the generated project, run

```sh
export TENKEI_NATIVE=/absolute/path/to/tenkei/target/debug/tenkei
npm run --silent verify:model >model.json
```

This checks up to three `reserve` transitions from `init`. A verified model exits 0. To exercise a violation in a disposable copy, change the sold-out branch of `reserve` to return `{ remaining: 0, accepted: true }`. Run the check again. Expect exit 1 and a counterexample in `model.json`. Compare the driver with that trace using Wasm.

```sh
./node_modules/.bin/tenkei replay-counterexample stock.no_oversell model.json driver.js
```

The original driver rejects the second reservation. Expect exit 1 at step 2 with `/accepted`, expected `true` and actual `false`. If the driver agrees with the violating model, replay exits 0 and the invariant still fails. Exit 2 indicates an invalid report, missing trace or execution error. Repeat `--unit-path /command/value` with the appropriate JSON pointers for models whose ITF encodes unit values. Restore the model before continuing.

### Compare observable states and transitions

Run `npm run conform` in a generated project to replay the saved trace offline. With the model tools above, check the invariant and automatically replay a violation against the same driver. If the invariant holds, Tenkei runs seeded simulations.

```sh
./node_modules/.bin/tenkei conform stock.no_oversell driver.js --spec stock.qnt \
  --step reserve --max-steps 3 --samples 4 --seed 42 --invariant noOversell
```

Use `--counterexample model.json` to replay a saved violation, `--trace file.itf.json` for one or more histories, or `--spec stock.qnt --test reserveTest` for a named test. Repeat `--reference file.itf.json` to require additional states and edges without executing those files. Export `createDriver()` to isolate histories or reset all state on the initial command in a default driver.

For deterministic actions enabled in every reachable state, enumerate action orders. From a built Tenkei checkout with Quint on PATH, run

```sh
node npm/cli.js conform quantity examples/oracles/inventory.mjs \
  --spec examples/oracles/inventory.qnt --main inventory \
  --action reserve --action release --max-steps 3
```

The eight histories cover two observations and four distinct transitions, including self-loops. Depth ranges from 1 to 64. Tenkei rejects runs above `--limit` (default 256, maximum 4096 histories). Enumeration covers action orders within that depth. Internal choices can still be sampled.

Coverage uses the union of executed and reference histories. The initial observation counts as a state. Each edge consists of the previous observation, command and next observation. Only matching prefixes earn coverage. Inspect `missing`, `unexpected` and the first divergence per history. Hidden state and untried inputs remain outside this check.

Exit 0 means full agreement within this scope. A missing state or edge, divergence, or violated invariant exits 1, even when the driver reproduces the violation. Invalid input and tool failures exit 2. In CI use `verify-laws --strict --require conformance` with `quintChecks` for replay evidence. Require `quint` separately for bounded model checking.

### Run the implementation checks

With Rust installed on macOS or Linux, run `npm run test:rust`. This switches the Quint law to [a Rust driver](../npm/template/oracles/stock.rs) that calls `proof/lib.rs`. The unknown-command law continues to check JavaScript. On x86-64 Linux with [Anneal set up](../README.md#run-the-combined-stock-example), run `TENKEI_NATIVE=/absolute/path/to/target/debug/tenkei npm run prove`. Use the native binary built from this checkout. The test requires a direct crate receipt for `proof/lib.rs` and prints its scope. The proof excludes the JavaScript driver and Rust command wrapper. With all prerequisites installed, `npm run verify` runs the bounded model check, seeded Oracles checks including mutations and Rust tests with the direct Anneal proof in sequence. A failure stops the sequence.

To see why both checks matter, change `in_stock && !already_reserved` to `in_stock` in a disposable copy of `proof/lib.rs`. The one-unit history passes because it never presents an already reserved order while stock remains. The Lean specification checks all four Boolean combinations, including that one. The [starter check](../scripts/check-oracle-starter.sh) exercises this change.

## Connect your application

1. Define `command` and `observation` in each Quint state, including an initial reset. See the [Todo specification](../specs/todo.qnt).
2. Generate a trace with `quint test` for a named scenario or `quint run` for seeded exploration. Keep the ITF file to replay the same expectations after the model changes.
3. Write a driver that calls the public application API and returns the result and any state you want to check. Start each run with fresh state.

For Node.js, save the following as `check.mjs` in the generated stock directory and run `node check.mjs`. Drivers can return a value or a promise.

```js
import { readFile } from "node:fs/promises";
import { loadTenkei, replay } from "tenkei";
import drive from "./driver.js";

const trace = await readFile("stock.itf.json", "utf8");
const wasm = await loadTenkei();
console.log(await replay(wasm, "stock.no_oversell", trace, drive));
```

## Tenkei laws, Quint and Anneal

Import `oracleProperty`, `arbitrary`, `differs` and `quintChecks` from `tenkei/oracles`. The [Todo example](../examples/todo.oracle.test.ts) combines generated, constructed and fixed histories with a queue schedule. The [stock example](../npm/template/oracles/stock.oracle.test.js) passes a saved ITF string as `source: { trace }` or generates a history with `source: { spec, test }`.

Rust compiled to Wasm provides the seeded random stream, history selection, integer shrinking, state coverage, replay configuration, comparison, queue and clock operations, source analysis and mutation verdicts. JavaScript binds the application callbacks, records observations, runs tests and starts isolated Node processes. `tenkei lint`, `tenkei oracle-replay` and `tenkei oracle-gaps` ship with the package.

Use the seed, unit and path reported by the same generator version. If you migrate from a different generator, preserve failing inputs as fixed histories. See [migration notes](../docs/tanstack-compatibility.md).

The optional `proof` setting runs the native `tenkei prove request.json` command before registering histories. It requires [Anneal](https://github.com/google/anneal/blob/main/docs/alpha.md) on x86-64 Linux and a supplied Rust program, Lean specification and proof. The returned receipt identifies the exact verified scope. A passing proof does not establish that an unrelated driver implements the Quint model.

### Choose a Rust check

Start with Quint histories and the application driver. Add a Rust check when you have a specific claim about the implementation.

| Claim | Native command | Option in `quintChecks` |
| --- | --- | --- |
| The selected Rust function or crate meets a Lean specification | `tenkei prove` | `proof` |
| The original implementation satisfies assertions under a harness’s assumptions and bounds | `tenkei kani` | `kani` |
| An isolated function or reconstructed decision meets a Lean specification | [Experimental `prove-expanded`](../docs/expanded-proofs.md) | `expandedProof` |

Pass supported Rust directly to Anneal. For dependencies or operations outside its supported subset, write a Kani harness against the original implementation. Tenkei runs only the checks you request. A failed proof stops the run.

Use `console.table(rustChecks)` on the result of `quintChecks`. For Rust checks alone, import `runRustChecks` from `tenkei/oracles` and pass the same Rust options.

```ts
import { runRustChecks } from "tenkei/oracles";

const { rustChecks } = await runRustChecks({
  kani: { tenkei: "target/debug/tenkei", source: "examples/reservation/stock/Cargo.toml", harness: "online_orders" },
});
console.table(rustChecks);
```

Each row reports the backend, subject, status and detail. A direct proof keeps the scope from the Anneal receipt. With reconstruction, `bounded_comparison` reports the Kani check of the original call and `reconstructed_decision` reports the Lean proof of the generated function. No row claims that the original crate passed a whole-crate proof unless its direct receipt says so.

### Register checks in a Node test

Use Node’s built-in test runner and put Quint on PATH for this example. For an existing Vitest suite, [set the registration function](../examples/oracles/compat.test.ts) with `setOracleTest((name, body, timeout) => test(name, body, timeout))` before registering laws. Use `tenkei oracle-replay` for Node test files and `oracle-replay` for the Vitest entry below. Keep a literal `owns` list for mutation analysis. Reset state for every history and omit `proof` to run without Anneal.

```ts
import { oracleProperty, quintChecks } from "tenkei/oracles";
import drive from "./driver.js";

const id = "stock.no_oversell";
const { checks, receipt } = await quintChecks({
  id,
  source: { spec: "stock.qnt", test: "reserveTest" },
  createDriver: () => drive,
  proof: { request: "proof/request.json", tenkei: "target/debug/tenkei" },
});

oracleProperty({
  ...checks,
  id,
  owns: ["driver.js"],
  law: {
    statement: "Only the first reservation succeeds.",
    authority: "stock.qnt",
    limits: "One unit and two attempts.",
  },
});
```

For a standalone `request.json`, the Node wrapper reads the requested scope before launching Anneal. The receipt must match the selected functions, generic arguments, trait exclusions and assumed stubs. The compiler configuration must report the same stubs. With `wholeCrate: true`, a partial selection, an exclusion or an assumed stub fails the check.

Use the native executable path in `proof.tenkei`. Set `wholeCrate: true` to require crate scope. Tenkei runs a fresh verification, checks the receipt through Anneal and rejects tainted results. The inspector admits the `capture_alpha` Rust capture backend and the alpha semantics `mir_ast`, `mir_semantics` and `refinement`. It requires OS containment. Use trusted source and proof inputs. The native CLI returns 0 for success, 1 for a failed proof and 2 for setup, scope or receipt errors.

### Choose the code a law owns

`owns` tells `oracle-gaps` which surviving mutants to report as gaps. Name a file, or one function in it.

```ts
owns: ["src/stock.ts#reserve", "src/cart.ts#Cart.sum", "src/rates.ts"]
```

- A function entry also covers the functions defined inside it. It does not cover the functions it calls.
- Module data has a name too, as in `src/rates.ts#TABLE`. Functions held in that data need their own entries.
- Any law that reaches a mutant can detect it, even through another file. If nothing detects a mutant in code that no entry lists, the report calls it `uncovered`. That is a warning and does not count as a gap.
- An entry that names a directory, a missing file or an unknown function stops the check.

`oracle-gaps` stops if a law in a selected test file has no `owns`. `tenkei/oracles/compat` also refuses it when the test loads.

A mutant runs only the test files that reach its code without the mutant. Files whose laws own the function run first, and the first violation that repeats ends the runs. `laws` and `evidence` in `results.json` therefore name one detecting file, not every one. A mutant that no oracle reaches is `unreached`. Add a history that reaches it before you change the law. `summary.md` gives the cause of every other survivor and the next test to write.

Each mutant has 10 seconds beyond twice the normal time of its test files. A work-bound run is slower because it counts evaluations, so it is compared with a counted run without the mutant. When a run takes longer than twice its normal time, the check times the same file without the mutant again. If the machine has become slower, only the time beyond the new measurement counts, and a stopped mutant gets one more run. A short stall that ends before that measurement can still stop a mutant. When the time runs out, the outcome is `timeout` and `summary.md` gives a command that runs the next law without the mutant. If that law is slow by itself, raise `--mutant-budget`.

With `--source`, a failing law that does not own the selected code does not stop the check. If a law that does own it fails without a mutant, the other laws still judge. Mutants that only the failing law owns or reaches are `blocked`, and `results.json` has `"provisional": true`. The command still exits with 0, so read that field in CI. Fix the law, then pass the report to `--gaps-of` to run those mutants again.

Use `--no-mutants` to run the oracles without testing their coverage.

### Register a Vitest campaign

Install the two optional peers in your test project.

```sh
npm install -D vitest fast-check@4.10.2
```

Save this as `double.test.ts` and run `ORACLE_SEED=42 npx vitest run double.test.ts`.

```ts
import fc from "fast-check";
import { differs, oracleProperty, pass } from "tenkei/oracles/vitest";

oracleProperty({
  id: "double",
  law: { statement: "Addition doubles the input", authority: "arithmetic", limits: "0 to 100" },
  histories: { arbitrary: fc.integer({ min: 0, max: 100 }), runs: 20 },
  model: n => n * 2,
  driver(n, observe) { observe("result", n + n); },
  check: (_, trace, expected) => differs("result", "double", trace[0].value, expected) ?? pass,
});
```

Select the whole law with `-t double`. For a simple generated source, Vitest registers separate tests for each fixed seed, the random seed and a determinism check. Simple enumerated histories have individual tests. Laws with shared state coverage, fixed histories, constructed histories or calibrations run as a single campaign. Fixed and constructed histories each need unique names within their group. The constructed name `generated` is reserved.

### Replay a Vitest failure

Copy the `Replay` line printed for a failing random history. It includes the property, unit, seed, shrink path, file and test pattern. The command uses the invoking package manager. For example, the following npm command replays the first generated input in the preceding test.

```sh
ORACLE_PROPERTY=double ORACLE_SEED=42 ORACLE_PATH=0 ORACLE_UNIT='random seed: generated' npx --no -- oracle-replay double.test.ts -t '^double(?: | > )random seed: generated$'
```

A `Rerun` line selects a fixed seed or case by test name. For grouped campaigns it reruns the law. Keep the test file and the generator version with the command. A changed generator can interpret the same path differently.

Tenkei searches for a Vitest config that includes the requested file, starting in its directory. Pass `--config` to select it explicitly. Use `--env-prefix` if more than one prefix has replay variables. The runner checks that the named file recorded a matching property, seed and path with a positive run count. An unselected test cannot pass a replay.

Both Tenkei and TanStack Oracles publish an `oracle-replay` binary. If both packages are installed, use `npx --no -- tenkei oracle-replay --vitest` in place of `npx --no -- oracle-replay` to select Tenkei. See the [CLI comparison](../benchmarks/oracles/upstream-coverage.md) for tested combinations.

### Record a failing Quint history

In a Tenkei test, opt in to recording on the same `quintChecks` call you use for `oracleProperty`.

```ts
const { checks } = await quintChecks({
  id: "stock.no_oversell",
  source: { spec: "stock.qnt", test: "reserveTest", seed: "42" },
  capture: { mode: "node", directory: ".tenkei/failures" },
  createDriver: () => drive,
});
```

Choose `"node"` for supported Node operations or `"web"` for web APIs and explicit `io.call` effects. Recording includes driver creation. Tenkei saves the ITF, law, I/O tape, zero-based history index and Quint seed. For completed histories, it saves the first mismatch in `failure.mismatch`. If driver creation or a command throws, Tenkei saves `failure.exception` with the name, message and zero-based step (`"setup"` for creation), then rethrows the original value. If saving fails after a driver exception, an `AggregateError` carries both errors in that order. Passing runs and calibration-only changes produce no recording. Repeat runs can produce several files. Exclude the directory from version control and use disposable data.

Node captures also save failures from tracked callbacks, including timer and abort handlers, file operations, DNS lookups and child process callbacks. If the handler throws or returns a rejected promise, `failure.exception.step` is `"callback"`. This applies to `quintChecks` and `capture-node`. A driver exception takes precedence if both fail. Tenkei saves the tape only after tracked I/O settles. Replay runs the current handler so you can check a fix against the same tape.

To replay in a test, load the JSON and pass `{ id, recording, createDriver }` to `quintChecks`. To replay from the npm CLI, use `tenkei offline <recording.json> <driver.js>`. For failure recordings the CLI accepts a named `createDriver(io)` factory or the default `(command, io)` driver. It runs the entire saved history, including I/O after the first mismatch. A thrown command stops the history. Its tape can include I/O completed during settlement. If a fix needs additional I/O, replay stops at the missing call. Run the live test again to exercise that path. Exit 1 reports the first mismatch, exit 2 reports a replay or setup error, and exit 0 means the current driver matches the saved expectations. The [integration tests](../examples/oracles/recording.test.ts) remove the input file, reproduce a failure and check the corrected driver.

### Record and replay external I/O

Build this checkout to use the new commands. The npm CLI saves an ITF trace and its driver’s I/O together. Use global `fetch` and `WebSocket` inside the driver. Wrap other effects in `io.call`. Unwrapped operations can still run during playback.

```sh
./scripts/build-npm.sh
node npm/cli.js capture stock.no_oversell npm/template/stock.itf.json npm/template/driver.js stock.json
node npm/cli.js offline stock.json npm/template/driver.js
```

If the default driver throws during `capture` or `capture-node`, the CLI exits with code 2 and keeps the recording when all supported I/O has settled. Check `failure.exception` for the step, name and message. These files use `failure.source = "itf"` and have no generated seed. Replay uses the default export again. A missing module or invalid trace produces no recording.

When one task in a batch throws, another read may still be in progress. `quintChecks`, `capture`, `capture-node` and `offline` wait up to five seconds for tracked operations after the driver returns or throws. The wait includes immediate follow-up operations such as a write started by the read. Replay checks these calls even if the driver throws again. A timeout fails the run and saves no partial recording. It cannot undo live writes or cancel arbitrary work.

To change this wait, pass `--settle-timeout-ms 10000` before the positional CLI arguments. In `quintChecks`, put `settleTimeoutMs` inside `capture` for recording or alongside `recording` for playback. The lower-level `recordIO`, `replayIO`, `recordNodeIO` and `replayNodeIO` APIs reject outstanding operations by default. Pass `{ settleTimeoutMs: 10000 }` as the last argument on both sides to enable the wait. Close resources explicitly.

With this wait enabled, the Node adapter follows driver-created timeouts, intervals, immediates and promise timers, including unreferenced timers. For example, a reservation can throw before its scheduled audit write starts. Tenkei records that write and checks its path and contents on replay without writing again. Return the promise from a timer callback so Tenkei waits for the whole operation, including time spent waiting on a promise created outside the driver. A callback that throws or rejects stops its interval and fails the run. Clear intervals when the work is done. On timeout the adapter cancels remaining tracked timers and rejects the run.

Callback tracking relies on the writable timer callback fields in Node.js 24. Other runtimes and custom schedulers may only expose the timer lifetime. Await detached work explicitly, including a promise chain started with `void` inside a callback.

For callback-based file operations, directory and descriptor calls, DNS requests, `exec`, `execFile` and `child.send` acknowledgements, return any follow-up work from the callback. For example, an async `fs.readFile` callback can wait for an earlier promise before writing an audit file. Tenkei records both operations and replays them without writing to disk. This also applies to error callbacks, UDP send acknowledgements and `server.getConnections()`.

When Tenkei delivers events to standard Node listeners, it tracks promises returned by each listener. This covers Worker and child process events, file watcher notifications, UDP messages and socket lifecycle events such as `connect` and `close`. Listeners still start in registration order without waiting for earlier promises. A rejected listener promise can produce a `"callback"` recording once I/O settles. A synchronous throw interrupts event delivery.

Await stream events such as `data`, custom emitters, transferred MessagePort listeners and detached work yourself. Tenkei leaves custom `emit` implementations alone. During tracked event delivery Tenkei reports promise rejections directly and does not emulate Node’s optional `captureRejections` mode.

The Node adapter also waits for `abort` listeners and `onabort` handlers on signals created inside the driver with `AbortSignal.timeout()`. This includes signals combined through `AbortSignal.any()`. Tenkei waits for promises returned by the listeners. Removing the last listener before the signal fires releases the wait. A timeout used only to guard a completed fetch does not keep the run open. If the settlement deadline wins, Tenkei removes the pending driver listeners.

For a controller created with `new AbortController()` inside the driver, call `abort()` before the run ends. Tenkei waits for promises returned by handlers that fire. An unused controller does not delay completion. A combination created with `AbortSignal.any()` keeps the timeout behavior if any tracked input has a timeout. Signals from the host, previously cached constructors or methods and direct prototype calls can bypass tracking.

#### Browser timers

Use a dedicated page or Worker for [timer-driven I/O](../examples/browser/timers.html). Pass the same options on both sides.

```ts
import { recordIO, replayIO, type WebIOOptions } from "tenkei/io";

const options: WebIOOptions = { timers: "realm", settleTimeoutMs: 5000 };
const driver = () => {
  setTimeout(() => fetch("/audit", { method: "POST", body: "reserved" }), 25);
};
const { tape } = await recordIO(driver, options);
await replayIO(tape, driver, options);
```

Use a dedicated page or Worker. Realm mode tracks function callbacks from `setTimeout`, `setInterval`, and, where available, `requestAnimationFrame` and `requestIdleCallback`. It also waits for `onabort` and `abort` listeners on signals created with `AbortSignal.timeout()` during the run, including combinations made with `AbortSignal.any()`. A timeout used only as a fetch deadline does not keep the run open.

Tenkei waits for promises returned by these callbacks. On exit it cancels pending callbacks, removes tracked listeners and restores the original functions. Callbacks that already started can still run. Scheduling uses the browser’s clock. Manual controllers created in the realm during the run follow the same rules as in Node. Await work from cached functions, pre-existing controllers and custom schedulers yourself. The Web adapter leaves scheduling unchanged by default.

Timers run on the real clock. Only their I/O goes on the tape. Changes in callback order can cause replay drift. Keep work in each callback within the deadline. Once a callback starts, a timeout cannot cancel arbitrary code that resumes later.

Use [a recording in Vitest](../examples/oracles/recording.test.ts) or import `recordIO` and `replayIO` from `tenkei/io` in Node and browsers.

You can read a `fetch` response while the server is still sending it. The [stock example](../examples/browser/websocket.html) reads the first event, sends a reservation over WebSocket and reads the next event from the same HTTP response. Replay checks the order of the reads and sends, including cancellations, and reproduces body errors. Read the body or cancel it inside the driver. For an open-ended feed, stop after a finite number of events. Tapes keep the bytes you read in memory.

In Node, a streaming POST can read a reply before closing the upload. The [duplex tests](../ts/io.test.ts) send a byte, wait for the server to reply and then send the last byte. Replay checks the upload one chunk at a time and rejects changes when the driver finishes. Close the upload inside the driver.

Create WebSocket clients inside the driver and wait for them to close. Replay checks the URL, requested protocols, outgoing text or bytes and local close arguments. It delivers recorded events without opening a connection. The [browser example](../examples/browser/websocket.html) and [offline tests](../ts/io-websocket.test.ts) cover text, binary messages, connection failures and concurrent clients. Received data and remote close reasons are stored in the tape. Use test data. The adapter does not reproduce network timing, exact backpressure or custom WebSocket libraries.

For Node.js drivers, replace `capture` with `capture-node`. The same `offline` command detects the format and runs the current driver code. The [Node adapter](../ts/node-io.ts) records these operations.

- Common file operations and promise-based file handles with positional and vectored I/O.
- Filtered copies with `fs.cpSync`, `fs.cp` and `fs.promises.cp`. Replay calls the current filter on each recorded source and destination pair, including skipped entries. It checks Boolean decisions, errors and supported I/O inside the filter. The asynchronous APIs also accept a filter that returns a promise. Offline playback does not recreate the copied tree. Record any reads of the output inside the driver.
- Temporary directories from `fs.mkdtempDisposableSync` and `fs.promises.mkdtempDisposable` on Node versions that provide them. Use `using`, `await using` or `remove()` inside the driver. Replay returns the recorded path and checks cleanup order without touching the directory.
- Whole-file operations through `fs.promises.readFile`, `writeFile` and `appendFile` with a `FileHandle` opened inside the driver. You can mix these with `handle.read`, `write`, `readv` and `writev`. Offsets and lengths count bytes even for multi-byte elements.
- Line iteration through `FileHandle.readLines()`. Tenkei replays the bytes through Node’s line reader, including UTF-8 characters split across reads and CRLF endings. Use `await using` or an explicit close if you stop early.
- Byte streams from `FileHandle.readableWebStream()`, including streaming uploads through `fetch`. Replay checks read sizes, cancellation reasons and `autoClose`. You can supply a buffer with `getReader({ mode: "byob" })`. The default leaves the file open. Set `autoClose: true` to close at EOF or cancellation. File bytes are stored in the tape.
- Directory traversal with `opendirSync`, `opendir` and `fs.promises.opendir`. Each open has its own cursor. Replay preserves entry order, file types, end of directory and early exits from `for await`. Close manual cursors before returning.
- File notifications from `fs.watch` and `fs.promises.watch`, including cancellation with an `AbortSignal`. Replay delivers the names and event types Node reported during capture. For polling with `fs.watchFile`, listeners receive the recorded current and previous file stats. Call `close()`, finish the async iterator or use `fs.unwatchFile` before the driver returns. Operating systems may combine or omit notifications. Replay preserves the observed events without reproducing their wall-clock timing.
- Pattern matching with `globSync`, `glob` and `fs.promises.glob`. Replay checks patterns, options and where async iteration stops. For `exclude`, pass an array of patterns or a synchronous function returning a boolean. Replay calls the current function with each recorded path or `Dirent` and checks its decision or exception. Use the argument alone for candidate metadata. Node’s private `this` binding is unavailable.
- Read and write streams created from a path, a driver-owned descriptor or a `FileHandle`. Use `handle.createReadStream()` or `handle.createWriteStream()`, or pass the handle as the `fd` option. Streams close the handle by default. Listeners receive one `close` event on the handle whether a stream or your code closes it. Set `autoClose: false` to reuse it and call `handle.close()` after the streams finish.
- File descriptors opened inside the driver with `fs.open` or `fs.openSync`. You can mix callback and synchronous calls to `read`, `write`, `readv`, `writev`, `fstat`, `fchmod`, `fchown`, `futimes`, `ftruncate`, `fsync`, `fdatasync` and `close`. Close each descriptor before returning. Replay preserves callback completion order, fills only the bytes read into the supplied Buffer, typed array or DataView and checks outgoing bytes without opening a file. String writes also work.
- Synchronous child processes, plus `spawn`, `exec`, `execFile` and `fork`. Replay delivers recorded output, IPC messages and exit events without starting a child.
- Node workers created inside the driver. Replay checks `workerData`, posted messages and stdin, then delivers the recorded messages, stdout, stderr, errors and exit codes without launching a thread. Transferred `ArrayBuffer` instances detach on replay. Sliced views retain only their visible bytes, so offsets and shared backing storage can change. For shared buffers, use the message protocol below.
- Message ports passed in `workerData` or sent in either direction through a worker or another port. Tenkei preserves repeated references to the same port within a message, checks each port’s outgoing messages and replays incoming messages in order. Close the ports and await worker exit before the driver returns.
- DNS lookups and queries via `node:dns`, including callback and promise resolvers. Use a dedicated `Resolver` to choose a nameserver. Global `setServers` calls are rejected.
- Plain TCP clients and servers via `node:net` and UDP via `node:dgram`. Replay checks outgoing bytes and delivers incoming data without binding a port or contacting the peer. See the [offline tests](../ts/node-channel.test.ts).
- TLS clients and servers created with `tls.connect` and `tls.createServer`, plus common HTTP/1.1 requests and responses via `node:http` and `node:https`. Replay delivers the recorded handshake outcome, negotiated protocol, peer leaf certificate and application bytes. No new handshake takes place. For deterministic HTTP tests, use `agent: false` and set `res.sendDate = false` when the date is irrelevant. A changed date changes the bytes Tenkei checks.

```ts
import { readFile } from "node:fs/promises";
import { recordNodeIO, replayNodeIO } from "tenkei/io/node";

const read = () => readFile("package.json", "utf8");
const { tape } = await recordNodeIO(read);
const text = await replayNodeIO(tape, read);
```

Use a dedicated process, await child exits and close sockets before returning. Descriptors opened outside the driver, detached children and IPC handle transfers are unsupported. Cached constructors and functions, existing workers and native extensions can bypass interception. The adapter presents a `net.Socket` with the supported TLS methods. Custom socket classes, TLS session resumption, certificate chains and custom secure contexts are outside this adapter’s scope. A failed incoming TLS handshake stops recording. Keep recordings private. They can include file contents, process arguments, worker output, IPC messages and decrypted network traffic.

If the parent and one worker take turns accessing a fixed-size or growable `SharedArrayBuffer`, enable snapshots on both commands.

```sh
tenkei capture-node --worker-memory stock.no_oversell stock.itf.json shared-driver.js shared.json
tenkei offline --worker-memory shared.json shared-driver.js
```

In TypeScript, pass `{ workerMemory: "messages" }` as the last argument to `recordNodeIO` and `replayNodeIO`, or set `workerMemory: "messages"` in [quintChecks](../examples/oracles/recording.test.ts). Send the buffer or its views from the parent in `workerData` or `postMessage`. Make parent writes immediately before sending a request. Wait for the reply before reading the result. The worker must finish writing before replying and wait for the next request.

For a growing stock counter, create `const state = new Int32Array(new SharedArrayBuffer(4, { maxByteLength: 8 }))` in the parent. Pass `state` as `workerData`. In the worker, call `state.buffer.grow(8)`, write the second counter and reply. Read `state[1]` in the parent after the reply. The [installed CLI test](../scripts/check-npm.sh) runs this example after deleting the worker file.

Playback checks the bytes and capacity at each send and restores the recorded length and bytes before each worker event. It grows the original buffer so length-tracking views see the new elements and fixed-length views keep their length. Changes to the maximum capacity or the length at a send cause drift.

**Recordings include the entire shared buffer**, even bytes outside a view. Use one buffer object per backing store and one live worker per store. Tenkei cannot detect aliases created with `structuredClone`. Pass shared buffers directly through `workerData` or `worker.postMessage`. Use ordinary messages on transferred ports for requests and replies, including nested reply ports. Wait for each reply before changing memory or sending another request. Close the ports and await worker exit. Shared buffers in replies or port payloads and parent-side `Atomics.wait` or `waitAsync` are unsupported. Snapshots cannot reproduce races or thread scheduling.
