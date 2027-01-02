<h1 align="center">
  <img src="docs/logo.png" width="144" alt="Tenkei">
</h1>

Tenkei is a Rust verification framework for testing design decisions against running code. Describe the behavior in [Quint](https://quint-lang.org/), run the same commands against your application and keep failing histories as regression tests.

[Start with Rust](#start-a-rust-project) · [Add a Cargo test](#use-tenkei-in-an-existing-crate) · [Run in CI](#verify-a-rust-project-in-ci) · [Choose a proof](#choose-a-rust-check) · [TypeScript and WebAssembly](#typescript-and-webassembly) · [Agent skills](#agent-skills)

## Start a Rust project

You need stable Rust and Cargo. Run these commands from the Tenkei checkout with a new destination directory. The starter includes a recorded model history, so the first check runs without Node.js, npm or Quint.

```sh
cargo build --locked --bin tenkei
target/debug/tenkei init target/stock --path .
cargo run --manifest-path target/stock/Cargo.toml
cargo test --manifest-path target/stock/Cargo.toml --locked saved_history
```

Expect `stock.no_oversell passed (3 observations)`. There is one item in stock. The application starts, accepts one reservation and rejects the next. The [model](npm/template/stock.qnt) supplies the expected observations. The [Rust driver](src/templates/stock.rs) receives only the commands.

Try changing `remaining > 0` to `remaining >= 0` in `target/stock/src/main.rs` and repeat `cargo run --manifest-path target/stock/Cargo.toml`. Tenkei reports the first incorrect response.

```json
{"law":"stock.no_oversell","step":2,"path":"/accepted","expected":false,"actual":true}
```

Restore the condition and rerun the test. Keep the history alongside the model so you can reproduce this case even after the specification changes.

## Use Tenkei in an existing crate

Add the checkout as a development dependency from your application directory.

```sh
cargo add --dev --path /absolute/path/to/tenkei
cargo add --dev serde_json
```

Copy the generated `stock.itf.json` to `tests/stock.itf.json`. Save the following as `tests/stock.rs` and run `cargo test --test stock`. Replace the example closure with calls to your public API. Each history gets a fresh driver.

```rust
use serde_json::json;
use tenkei::{conformance, read_trace};

#[test]
fn no_oversell() -> Result<(), Box<dyn std::error::Error>> {
    let history = read_trace(include_str!("stock.itf.json"))?;
    let report = conformance::replay("stock.no_oversell", vec![history], &[], || {
        let mut remaining = 1;
        move |command| {
            let accepted = match command.as_str() {
                Some("start") => true,
                Some("reserve") if remaining > 0 => {
                    remaining -= 1;
                    true
                }
                Some("reserve") => false,
                _ => return Err(format!("unknown command: {command}").into()),
            };
            Ok(json!({ "remaining": remaining, "accepted": accepted }))
        }
    })?;
    assert!(report.passed(), "{report:#?}");
    Ok(())
}
```

Pass additional histories in the vector. The third argument accepts reference histories whose states and transitions must be covered by the runs. A transition consists of the previous observation, command and next observation. Only the matching prefix earns coverage. A missing edge fails the check even when every executed response matches. These checks cover public observations within the selected histories.

Use [the Todo driver](examples/todo.rs) for typed commands, [the campaign](examples/campaign.rs) for shrinking failures and [a registered law](tests/compiled_law.rs) to connect a test to mutation analysis.

### Comparison rules

Step zero is the initial state. The first mismatch includes a JSON Pointer in `path`. An empty path refers to the entire observation. Array order matters. Object key order does not. A missing field differs from `null` and the corresponding `expected` or `actual` key is omitted from the report.

Use strings, booleans, records, lists and JavaScript-safe integers in the two trace fields. Tuples become arrays. Project sets and maps to ordered lists in Quint. For JavaScript-specific values, see the [data encoders](ts/data.ts).

## Opt in to Rust domain checks

Run any combination of these checks with the Rust CLI.

```sh
tenkei lint --domain src
tenkei lint --domain-design src
tenkei lint --domain-persistence src
tenkei lint --domain-deps Cargo.toml
tenkei lint --domain-clippy Cargo.toml
```

`--domain` scans a file or source directory for exposed newtype fields and construction paths that can bypass validation. A handwritten `Deserialize` passes if it can reject a value with `Error::custom`, `invalid_value` or `invalid_length`. A newtype is a struct with a single raw value, also behind a `Box`, `Arc`, `Rc`, `Cow` or a borrow, and beside `PhantomData` fields. Besides `Default` and `Deserialize`, the scan reports derives such as `From`, `FromStr`, `Constructor` and `DerefMut`, `FromIterator` implementations, and functions outside the type that wrap a raw argument as it is. It skips `From` implementations and constructors that take only scanned newtypes or enums without raw values, `unsafe` constructors, and a derived `Deserialize` whose field names a `deserialize_with` function. The scan matches types by name within each target. Source checks skip development-only code, including the files of a module declared as `#[cfg(test)] mod tests;` when the declaring file is scanned too. `--domain-deps` flags normal and build dependencies in a package manifest. Only `--domain-clippy` builds the library, using Clippy to check wildcard enum match arms.

Use `--domain-design` independently or alongside `--domain`. It reports mutable access to primitive newtypes and known clock, randomness and I/O calls as errors. It warns about optional fields beside a state enum, primitive aliases and string errors. It also flags writes to `self` that can remain after an error return, calls whose argument names appear in each other's place, `TryFrom` and `FromStr` implementations that wrap raw input without checking it, and public results that hide the concrete error type.

The check for remaining writes follows branches, loops, `let ... else` and changes to standard collections held in fields. It skips an error branch that writes the same field again, since that is a rollback. It also counts a call to another method on `self`, or on one of its fields, that writes to it, when that method is in the scanned files. Writes through `get_mut`, map entries, destructured fields and the guards of `Mutex`, `RwLock` and `RefCell` count too, including in methods that take `&self`. A state change passes `domain-transition-bypass` when the method first tests the current state, or calls a method on `self` with `?` or in a condition.

The clock, randomness and I/O check also follows glob imports such as `chrono::prelude::*` and reports `elapsed()`, standard streams and `process::exit`. Argument names are compared through getters and conversions such as `as_str()`. A struct literal that sets two fields of the same type from each other's local is reported as well.

The design checks also flag direct assignments to state fields, adjacent parameters of the same type, discarded results of `validate`, `is_valid` and of scanned `check`, `ensure`, `verify` and `authorize` functions, optional collections and string event tags. These syntax-based warnings are prompts for review.

### Find SQL updates that bypass a state machine

A checked transition in Rust does not stop another module from running `UPDATE orders SET state = 'shipped'`. It also does not stop a write based on a stale read. Declare the tables that hold state in `tenkei.toml`, then run `tenkei lint --domain-persistence src`.

```toml
[lint.state-tables.orders]
writers = ["src/store/orders.rs"]
guards = ["state", "version"]
conflict-key = ["tenant_id", "id"]
```

- `domain-persistence-bypass` reports a write outside `writers`. List files or directories relative to the working directory.
- `domain-unguarded-update` reports an `UPDATE` or `DELETE` whose `WHERE` clause does not compare every column in `guards` with a supplied value. Use the source state to restrict the transition and a version to reject stale requests. `REPLACE`, `INSERT OR REPLACE` and `TRUNCATE` cannot compare these columns, so they are always reported.
- `domain-unchecked-update` warns when a guarded write runs through `execute`, `fetch_optional`, `fetch_all`, `query`, `query_opt` or `simple_query` and the code drops the result. `execute_batch` and `batch_execute` never return the count, so they always warn. Zero changed rows means that a guard rejected the write.
- `domain-conflict-key` checks the optional `conflict-key` when an INSERT uses `ON CONFLICT`. For this table, use `ON CONFLICT (tenant_id, id) DO NOTHING` to handle only the intended conflict. Omitting the target could silently discard a row after an unrelated unique index is added. The rule also covers `DO UPDATE`. It compares simple column names in any order, ignoring case. Named constraints and expressions are reported because the check cannot resolve them. It does not inspect the database, check partial index predicates or require plain inserts to handle conflicts. Use `conflict-key = "any"` to require untargeted `ON CONFLICT DO NOTHING` when multiple unique indexes represent the same retry. A concurrent insert can violate either index. Use this only if all unique conflicts are safe to ignore.

This statement passes in `src/store/orders.rs`.

```sql
UPDATE orders SET state = 'paid', version = version + 1
WHERE id = $1 AND state = 'draft' AND version = $2
```

These rules are errors by default, except `domain-unchecked-update`. A guard counts when it is joined with `AND` and uses `=`, `IN`, `IS NULL` or `IS NOT DISTINCT FROM`. With `OR`, every alternative must compare the column. A comparison inside `CASE`, a negated condition and a value read again from the table do not count. Names in SQL Server brackets and `UPDATE o SET ... FROM orders o` are recognized. Upserts with `DO UPDATE` or `ON DUPLICATE KEY UPDATE` are updates too.

The check reads SQL in Rust string literals, including macro arguments. It does not see table names inserted at runtime, SQL files, query builders such as Diesel's, or writes from other programs. In a `MERGE`, each clause that updates or deletes rows needs the guards in its own condition or in `ON`. `UPDATE` and `SET` must be in the same literal. If you append the `WHERE` clause at runtime, the first part is reported. MySQL `#` comments and backslash escapes in strings are not supported. `domain-unchecked-update` follows SQL through local variables and through constants in the scanned files. It skips a constant from another file when files define the same name differently. It also follows a loop over an array of statements, and a result whose only later use drops the count. A function that calls `changes()` or `affected_rows()` is not reported. It does not check how the code uses a row count that it keeps. Keep database constraints and permissions as the enforcement, and [replay the competing updates](crates/tenkei-refine/db/README.md).

### Find Rust oracles that cannot fail

`conformance::replay`, `conformance::check`, `campaign::evaluate`, `campaign::verify_determinism` and `isolation::audit` return `Ok` even if the implementation broke the law, because the failure is inside the report. `tenkei lint --oracle tests/stock.rs` reports `unread-report` as an error when a test drops that value, asserts only `is_ok()`, handles only `Err`, or reads only counts such as `histories` and `reach`.

```rust
assert!(replay(law, histories, &[], driver).is_ok()); // always passes if the driver runs
assert!(replay(law, histories, &[], driver)?.passed());
```

`campaign::run_campaign`, `calibrate`, `replay` and `tenkei::compare` return the violation as their error instead. The same rule reports them when a test throws that error away with `let _ =`, `drop` or `.ok()`.

The rule follows imports, locals, and functions of the same module that return such a value. It does not follow a report that is passed into another function.

`--oracle` also reports these problems, including inside `oracle_test!`:

| Rule | Problem |
| --- | --- |
| `no-disabled` | The test is ignored, its `cfg` is always false in tests, or it returns before its first check |
| `no-unit-test` | No statement of the test can fail, or its only check compares a value with itself |
| `oracle-property-only` | The test uses `proptest!`, `quickcheck`, `bolero`, `arbtest` or `test_strategy` directly instead of a campaign |
| `replayable-seed` | The seed of `HistoryRoute::FixedSeed` comes from a clock, a process ID or random data |
| `no-oracle-disable` | `#[allow(tenkei::..)]` or `#[expect(tenkei::..)]` tries to turn a rule off |

### Find Rust models that are not pure

A model has to return the same plan for the same commands in every run. `tenkei lint --model tests/stock.rs#model` reports `pure-model` as an error when the model:

- reads a clock, randomness, the environment or the file system
- uses a static whose value can change, such as an atomic counter or a `Mutex`
- collects or appends the items of a standard `HashMap` or `HashSet` in table order

The check follows functions, methods, constants and statics of the same file, including other modules in it. It follows a method if the receiver's type is clear from a parameter, a constructor, a declared type, a field or a return type. It does not follow trait default methods, macro-generated code or other files. Sorting anywhere in the function counts as restoring the order.

### Keep probes out of release builds

`tenkei lint --production src/service.rs` reports `probe-form` when a call to `Probes::record` can reach a release build, when its name is not a `package#name` literal, or when its condition changes the state that it observes, as `items.pop().is_some()` does. It finds probes in local variables, in struct fields of the same file, and behind locks and options. Elsewhere it recognizes a `record` call by a name of the `package#name` form.

### Adjust lint levels

Six rules are off by default because they also match ordinary code, such as data transfer types and application services. Turn them on in `tenkei.toml` for a crate that holds only domain types.

```toml
[lint.rules]
domain-async = "warn"
domain-multiple-options = "warn"
domain-primitive = "warn"
domain-primitive-argument = "warn"
domain-public-field = "warn"
domain-public-setter = "warn"
```

Set individual levels in `tenkei.toml` in the working directory. CLI flags still select which checks run. Unlisted rules keep their default levels.

```toml
[lint.rules]
domain-validation-discarded = "deny"
domain-swappable-arguments = "off"
unused-ignore = "warn"
unknown-rule = "deny"
```

To suppress a Rust CLI lint on the next line, put `// tenkei-ignore domain-constructor` on its own line, replacing `domain-constructor` with the diagnostic's rule name. In Cargo.toml use `# tenkei-ignore domain-dependency`. An optional reason can follow the rule name. By default, unknown rule names and unused exclusions for active checks produce warnings.

## Verify a Rust project in CI

Run `cargo test --locked --test stock` for the integration test above. For the generated project, use the saved-history command from the quickstart. Commit the lockfile and fixtures. Run a separate job with Quint on PATH to check the current specification.

```sh
# From the Tenkei checkout after the quickstart
cargo test --manifest-path target/stock/Cargo.toml --locked
target/debug/tenkei verify target/stock/stock.qnt --main stock \
  --step reserve --invariant noOversell --max-steps 3
```

The checkout uses Quint 0.33.1. You can install it with `npm ci --ignore-scripts` and add `$PWD/node_modules/.bin` to PATH. The first command exercises both the saved history and a fresh `reserveTest` from Quint. The second checks the model invariant with Apalache and requires Java 21. A passing invariant applies to the model within the bound. Replay a counterexample against the implementation to find out whether the application also exhibits the failure.

For a separate executable, use the native CLI. The driver reads a JSON array of commands from standard input and writes an array of observations to standard output. Each trace starts a fresh process.

```sh
target/debug/tenkei conform stock.no_oversell --trace target/stock/stock.itf.json \
  --reference target/stock/stock.itf.json -- ./my-driver
```

Repeat `--trace` for each run. Use `--reference` for additional required coverage without executing that file. The JSON report includes missing and unexpected states and edges. Exit codes are 0 for agreement, 1 for divergence or missing coverage and 2 for invalid input or driver failure.

### See where a history diverged

Add `--view` to open the result in [Fukan](https://github.com/bokuweb/fukan) at the first divergence. Fukan is optional and needs Node.js 24. Put its command on PATH from a Fukan checkout with `npm ci && npm run build && npm link`.

```sh
target/debug/tenkei conform stock.no_oversell --trace target/stock/stock.itf.json \
  --view -- ./my-driver
```

Fukan also lists the required transitions that no run confirmed. If a transition appears only in a `--reference` trace, select it to open that trace.

Tenkei prints the JSON report first, then waits for the viewer. Press **Ctrl+C** to close it. The exit code still reports the check, even if Fukan is missing. Leave `--view` out of CI. The npm `conform` command accepts the same option, including for histories generated with `--spec`.

### Use a Cargo test as the driver

If the implementation is only reachable from a test, name the test instead of a program. Tenkei compiles the target, finds its test executable and runs the test once per trace.

```sh
target/debug/tenkei conform stock.no_oversell --trace tests/stock.itf.json \
  --test stock --exact replay
```

Choose `--lib`, `--bin NAME` or `--test NAME`, and pass the full test name to `--exact`, such as `inventory::tests::replay`. Run from one Cargo package with its lockfile. The test reads the command array from the file named by `TENKEI_COMMANDS` and writes the observation array to the file named by `TENKEI_OBSERVATIONS`, so it can print freely.

```rust
#[test]
#[ignore = "driven by tenkei conform"]
fn replay() {
    let input = std::env::var("TENKEI_COMMANDS").unwrap();
    let commands: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(input).unwrap()).unwrap();
    let mut stock = Stock::default();
    let observations: Vec<serde_json::Value> =
        commands.iter().map(|command| stock.apply(command)).collect();
    let output = std::env::var("TENKEI_OBSERVATIONS").unwrap();
    std::fs::write(output, serde_json::to_string(&observations).unwrap()).unwrap();
}
```

`#[ignore]` keeps a plain `cargo test` from running the driver without a trace. Tenkei runs ignored tests too. Test output goes to standard error, and the JSON report stays on standard output. Tenkei exits with code 2 if the test does not exist, fails or writes no observations, or if the selection produces more than one test executable. `--timeout-ms` applies to each test run, not to compilation.

### Keep reviewed transitions in CI

Two histories can cover the same number of states and edges while checking different operations. For example, replacing the second `reserve` with `retry` can remove the sold-out reservation check even if both commands return the same value.

Save a passing report from the reviewed revision. Use the same law name when you run the candidate. Keep the reviewed file outside the candidate's control.

```sh
# Run on the reviewed revision
target/debug/tenkei conform stock.no_oversell --trace stock.itf.json \
  -- ./my-driver > reviewed.json

# Run on the candidate revision with the saved report
target/debug/tenkei conform stock.no_oversell --trace stock.itf.json \
  --coverage-base reviewed.json -- ./my-driver
```

A passing candidate must retain every reviewed state, transition and complete history. You can add histories or run them in a different order. Missing IDs appear in `coverageLoss` and cause exit 1. An invalid report, failed baseline or different law causes exit 2. In a Cargo test, use `current.missing_from(&reviewed)?.is_empty()` with two passing `tenkei::conformance::Report` values.

Rust and Wasm use SHA-256 over compact JSON with sorted object keys. A transition includes the previous observation, command and next observation. Each entry in `historyIds` identifies a distinct sequence of commands and expected observations, including step zero. Reordering operations or removing a repeated retry changes the ID even when the same edges remain. Running the same history twice produces one ID. Reference traces contribute states and edges only.

Keep the original traces alongside the reviewed report. If the report predates `historyIds`, regenerate it with the new CLI on the reviewed revision before editing the traces. To extend a scenario, retain the original trace and add the longer one separately.

### Explore concurrent responses

A stock refresh can return after a reservation and put a sold-out item back on screen. Run the [Rust example](examples/queue_exploration.rs) to find and replay that order.

```sh
cargo run --locked --example queue_exploration
```

The FIFO run passes. `tenkei::runtime::explore_queues` finds the stale display when the reservation arrives first. `QueueSchedule::new(vec![1, 0])` reproduces it. Applying only newer revisions keeps the item sold out in both orders.

Give each run a fresh application and runtime. Return the report from `Runtime::run_queued` or an application error. Each queue releases in FIFO order. Tenkei explores choices between active queues as requests arrive and leave. Only explicitly gated responses are under its control. The rest of the application must behave deterministically.

A violation includes the release labels and choices for replay. A stalled runtime, a changed prefix, or an exhausted budget fails the check. At the run limit, the choices describe the next untested prefix.

### Collect Rust runtime evidence

```sh
rustup component add llvm-tools-preview
cargo build --locked --bin tenkei
target/debug/tenkei collect target/stock-evidence --test compiled_law --exact empty --coverage
```

Run from one Cargo package with its lockfile. Choose `--lib` or `--test NAME`. The output directory must be new. Compiled tests report each executed `oracle_test!` registration, including calls generated by macros. Pass the resulting files to `tenkei gap --manifest target/stock-evidence/laws.json --law-tests target/stock-evidence/tests.json --output target/stock-gaps` with cargo-mutants 27.1.0 installed. Each mutant builds in its own copy of the workspace, even when a Cargo wrapper sets a shared target directory.

LLVM coverage records executed lines, including calls through trait objects. On Linux, add `--io` with `strace` installed to save file and network syscall counts for the test process and descendants. Counts include harness activity. Neither coverage nor counts infer every possible call target, replay I/O or change a law's declared ownership.

## Verify the Rust implementation

### Choose a Rust check

Start with Quint histories and the application driver. Add a Rust check when you have a specific claim about the implementation.

| Claim | Native command | Option in `quintChecks` |
| --- | --- | --- |
| The selected Rust function or crate meets a Lean specification | `tenkei prove` | `proof` |
| The original implementation satisfies assertions under a harness’s assumptions and bounds | `tenkei kani` | `kani` |
| An isolated function or reconstructed decision meets a Lean specification | [Experimental `prove-expanded`](docs/expanded-proofs.md) | `expandedProof` |

Pass supported Rust directly to Anneal. For dependencies or operations outside its supported subset, write a Kani harness against the original implementation. Tenkei runs only the checks you request. A failed proof stops the run.

### Run the combined stock example

Install the [build prerequisites](#build-and-test) first. On x86-64 Linux with glibc, run the following from the repository root.

```sh
cargo install --locked cargo-anneal@0.2.0-alpha.18
cargo anneal setup
./scripts/build-npm.sh
./scripts/check-anneal.sh
```

The script uses Anneal's standalone Lean starter with [the Rust function that reports sold-out stock](examples/stock/remaining.rs). It checks that the function returns zero, rejects a request for whole-crate assurance, then changes the return value in a temporary copy and requires the proof to fail. The Vitest example runs the JavaScript driver against Quint histories. An independent [Rust test](tests/compiled_law.rs) reads the same scenario from ITF and compares the Rust method's output. The proof covers the scalar return value only. Anneal is experimental.

For a whole-crate example, run `./scripts/check-anneal-crate.sh`. The [reservation proof](examples/anneal) covers all combinations of availability and prior reservation. The script also checks that permitting a second reservation breaks the proof. For a supported Cargo package, use `tenkei prove --manifest-path Cargo.toml --proof-dir proof --crate` with `Spec.lean` and `Proof.lean` in the proof directory. In TypeScript, set `proof.request` to `{ manifestPath: "Cargo.toml", proofDir: "proof" }`.

To verify one named Rust function, pass `--select read_remaining` in place of `--crate`, or set `proof.request.select` in TypeScript. Tenkei checks the selected root in the receipt. The [memory example](scripts/check-anneal-memory.sh) uses Anneal’s experimental MIR Profile v2 to prove that a pointer load returns the stored value. The caller must supply a live, aligned, initialized allocation with four readable bytes. The script checks that flipping one bit breaks the proof. Other functions in the package remain outside that claim.

For a generic function, supply concrete arguments. The [generic example](scripts/check-anneal-generic.sh) proves the reservation rule with duplicate prevention enabled. The same proof fails for `can_reserve::<false>`.

```sh
tenkei prove --manifest-path Cargo.toml --proof-dir proof \
  --instantiate '{"path":"can_reserve","args":["true"]}'
```

In TypeScript, set `proof.request.instantiate` to `{ path: "can_reserve", args: ["true"] }`. Repeat `--select` and `--instantiate` or pass arrays in TypeScript to request several roots. Tenkei checks the exact selection in the receipt. The proof covers only those instances.

When a crate also implements diagnostic traits, you can ask Anneal to exclude their local implementations. Anneal must establish that the verified code cannot reach those implementations. The [example](examples/anneal/diagnostics.rs) uses `macro_rules!` to generate the reservation rule and derives `Debug` for the error type.

```sh
tenkei prove --manifest-path Cargo.toml --proof-dir proof \
  --exclude-trait core::fmt::Debug --exclude-trait core::fmt::Display \
  --exclude-trait core::error::Error
```

These are the only supported exclusions. In TypeScript, set `excludeTrait` to one trait name or an array. You cannot combine exclusions with `--crate`, `wholeCrate: true`, or a function selection. **A receipt can say `crate_verified` even with exclusions.** Check `scope.excluded_traits` and `excluded_items` for the unverified code. Run [the regression check](scripts/check-anneal-diagnostics.mjs) with Node.js 24 on Linux to verify the rule and see Anneal reject the macro invocation that allows duplicates.

If a Cargo package puts its external adapters behind optional features, you can prove the core with those adapters disabled. The [feature example](scripts/check-anneal-features.sh) builds the default package, proves the offline configuration and checks that removing the duplicate guard breaks the proof.

```sh
tenkei prove --manifest-path Cargo.toml --proof-dir proof \
  --no-default-features --features safe-orders --crate
```

Use `noDefaultFeatures: true` and `features: ["safe-orders"]` in the TypeScript request. Tenkei checks that each requested feature appears in the receipt. Inspect `configuration.cfg` for the full set, including transitive features. The proof only covers that configuration. Anneal refuses the example’s default build because it uses an external dependency.

### Check heap-backed code and external calls with Kani

For heap-backed Rust, install Kani 0.68.0 and run `./scripts/check-kani.sh`. The [inventory harnesses](examples/kani/inventory.rs) check four consecutive orders and each valid transition for two units and three order IDs. A third harness calls two macro-generated implementations through `&mut dyn Handler`. It checks that submitting the same ID twice returns `Accepted` and then `Replayed`, including when the handler retries internally. Use `tenkei kani path/to/Cargo.toml --harness module::name` or pass `kani: { tenkei, source, harness }` to `quintChecks`. Kani checks the specified bounds independently of Anneal.

To check the [same package](examples/reservation/stock/src/lib.rs) with its [adapter](examples/reservation/adapter/src/lib.rs) enabled, use Kani.

```sh
tenkei kani examples/reservation/stock/Cargo.toml --harness online_orders \
  --no-default-features --features online,safe-orders
```

The harness checks every pair of 32-bit unsigned counts and both values of the duplicate flag. [Run the regression checks](scripts/check-kani-features.sh) to see Kani catch a missing duplicate guard and a capacity error inside the dependency. The TypeScript `kani` option accepts `features` and `noDefaultFeatures` for Cargo manifests. The result reports the flags Tenkei passed to Cargo.

## TypeScript and WebAssembly

The [Node.js and browser guide](docs/node.md) covers setup with Node.js 24+, the Wasm API and the generated TypeScript-compatible test project. The default runner uses Node's built-in test API. [Vitest with fast-check](docs/node.md#register-a-vitest-campaign) is optional.

- [Create a project](docs/node.md#start-a-tenkei-project) and [protect reviewed laws in CI](docs/node.md#protect-the-reviewed-laws-in-ci).
- [Compare observable states and transitions](docs/node.md#compare-observable-states-and-transitions) or [replay a model counterexample](docs/node.md#check-the-model-and-replay-a-counterexample).
- [Register Node tests](docs/node.md#register-checks-in-a-node-test) and [record external I/O](docs/node.md#record-and-replay-external-io).

JavaScript projects use `oracleProperty` and the npm CLI’s `verify-laws`. The native CLI supplies `verify`, `prove` and `kani`. Use `target/debug/tenkei` or `./node_modules/.bin/tenkei` to select the intended command.

## Agent skills

Start with [`$tenkei-mode`](skills/tenkei-mode/SKILL.md) to build or verify a change. It covers a Quint specification, model checking, model-based and property-based tests, interleavings, lint, Rust proofs, E2E and mutation testing. It reports each one as run, not applicable or blocked, with the reason. It also specifies and verifies existing state transitions the change touches, and points out unspecified ones it noticed elsewhere. For one specific check use [`$tenkei`](skills/tenkei/SKILL.md), which looks at the current change or failing check when you give no other instructions. Use [`$tenkei-setup`](skills/tenkei-setup/SKILL.md) for initial adoption or an upgrade.

```text
$tenkei-mode Add cancellation to reservations.
$tenkei Verify that retrying a reservation cannot deduct stock twice.
$tenkei Replay this failure and fix the first divergence.
$tenkei-setup Connect this crate to Tenkei and run a passing and failing check.
```

This checkout already exposes the skills to Codex and Claude Code. In another project, run one of these commands from its root. Use `.claude` instead of `.agents` for Claude Code.

```sh
# Rust projects can use a matching checkout or unpacked crate without Node
sh /absolute/path/to/tenkei/skills/tenkei-setup/scripts/link.sh .agents

# Projects with the npm package installed
node node_modules/tenkei/skills/tenkei-setup/scripts/link.mjs .agents
```

The shell installer uses absolute links to local files. Keep them out of version control. The npm installer uses relative links. Both preserve existing skills. You can also open `skills/tenkei/SKILL.md` in either distribution directly.

### Specialized skills

| Skill | Example request |
| --- | --- |
| [`$tenkei-mode`](skills/tenkei-mode/SKILL.md) | Build this feature and run every verification layer that applies. |
| [`$tenkei-poteto`](skills/tenkei-poteto/SKILL.md) | Verify a retry fix in pstack poteto-mode with the same history before and after. |
| [`$tenkei-explore`](skills/tenkei-explore/SKILL.md) | Find a rule that would catch a duplicate reservation and show the shortest failing history. |
| [`$tenkei-explain`](skills/tenkei-explain/SKILL.md) | Show me what this law promises before I approve it. |
| [`$tenkei-visualize`](skills/tenkei-visualize/SKILL.md) | Draw where this recorded history leaves the model. |
| [`$tenkei-setup`](skills/tenkei-setup/SKILL.md) | Connect this package to Tenkei and run a passing and failing example. |
| [`$tenkei-design`](skills/tenkei-design/SKILL.md) | Write a Tenkei law for a rejected order that must leave stock intact. |
| [`$tenkei-quint`](skills/tenkei-quint/SKILL.md) | Model the inventory transitions and check a bounded invariant. |
| [`$tenkei-replay`](skills/tenkei-replay/SKILL.md) | Replay this recording offline and locate the first changed request. |
| [`$tenkei-prove`](skills/tenkei-prove/SKILL.md) | Check the Rust return value and inventory adjustment. |
| [`$tenkei-review`](skills/tenkei-review/SKILL.md) | Find a defect that could pass this oracle. |
| [`$tenkei-evaluate-review`](skills/tenkei-evaluate-review/SKILL.md) | Reproduce each review finding and verify the fixes. |

In this checkout, the project instructions pair pstack's poteto-mode with Tenkei for changes involving state transitions, retries, ordering or replay. In a consumer project with both skills installed, try `$poteto-mode $tenkei-poteto Fix duplicate reservations on retry`. To reuse the pairing, copy the rule from this repository's `AGENTS.md` into your project instructions and point it at `.agents/skills/tenkei-poteto/SKILL.md` (or `.claude/skills/tenkei-poteto/SKILL.md` for Claude Code).

To make full verification the default in your project, add [this rule](skills/tenkei-setup/SKILL.md#make-full-verification-the-default) to its instructions. A request such as "verify this with Tenkei" then runs every layer.

To try a skill without changing your application, run `node node_modules/tenkei/skills/tenkei-explore/scripts/stock.mjs`. The probe uses a temporary directory and reports the injected error at step 2, path `/accepted`.

## Explore failures

Complete the [build setup](#build-and-test) first. The campaign calls Quint from your shell, and the Oracles checks compile the Wasm module. Run these commands from the repository root.

The [Rust campaign](examples/campaign.rs) and [TypeScript campaign](examples/quint-campaign.ts) can reduce a failing history and replay it across runtimes. A model must supply fresh expectations for each shorter candidate. A recorded trace alone only covers its original commands.

```sh
cargo run --locked --example campaign -- fixtures/todo-lifecycle.itf.json target/todo-replay.json
cargo run --locked --example campaign -- --replay target/todo-replay.json
```

The [Todo tests](examples/todo.oracle.test.ts) use the Node test runner and the Tenkei Wasm engine. Run `npm run oracle:check` to check compatibility, replay a seeded case and compare two mutation runs. A clean report covers the selected laws, inputs and mutations. It does not establish full API parity or prove correctness for every input.

## Replay a Linux guest

For an unmodified static Linux x86-64 executable or a BusyBox shell script, run the helper below. It downloads a checksum-verified Alpine kernel and initramfs. Install `qemu-system-x86_64`, `cpio`, `curl` and `sha256sum` on the host. The guest has no network by default. Pass `--network` to allow real requests during recording. Use test data and keep the recording private.

```sh
cargo build --locked --bin tenkei
./scripts/record-linux.sh session ./my-program
target/debug/tenkei io replay session
```

For a Node.js app that depends on thread timing, blocking waits or native addons, record the whole Linux guest. The [Node helper](scripts/record-node-linux.mjs) packages Node.js 24.24.0, its runtime libraries and the application directory. It checks the SHA-256 digests of the downloaded archives. You also need `ar` and `tar` with xz support.

```sh
node scripts/record-node-linux.mjs node-session ./app main.cjs -- "order trace.json"
target/debug/tenkei io replay node-session
```

Use a dedicated directory with only test inputs, the entry file and Linux x86-64 dependencies. The recording includes **every file in that directory**, including hidden files. Arguments after `--` go to the app. The guest has one virtual CPU and 768 MiB of memory by default. Pass `--memory-mib N` before `--` for larger apps. Replay runs the captured program, so record again to check a code change.

Run `node scripts/check-node-machine.mjs` with the Rust `x86_64-unknown-linux-musl` target installed to try the [inventory app](examples/io/node/orders.cjs). A Worker calls a [native Rust addon](examples/io/addon.rs) and updates a shared counter with `Atomics`. The test compares each observation with Quint, deletes the application and input trace, then replays the recording. The Rust proofs cover the reservation rules. They do not cover the Node-API bindings or thread scheduling.

For a custom guest image, supply the kernel and initramfs directly.

```sh
target/debug/tenkei io record custom-session --kernel vmlinuz --initrd initrd --network --disk data.raw
target/debug/tenkei io replay custom-session
```

The guest must print `TENKEI_EXIT=0` on the serial console and power off. Replay checks the full serial output using the same QEMU version. The [working example](scripts/check-machine.sh) sends commands from [Quint](examples/apps/inventory.qnt) to the same Rust inventory checked by Kani. It calls the reservation function verified by Anneal. The host checks every reply, then replays the guest after stopping the server. See the [I/O guide in Japanese](docs/io.md).

## Build and test

Run `cargo test --locked --lib` for the Rust library tests. For the full cross-runtime suite, use macOS or Linux with Rust, Cargo, Node.js 24 or later and Python 3 with SQLite. The TLS tests use the OpenSSL CLI to create a temporary localhost certificate. The first Quint run may download its evaluator from GitHub Releases.

```sh
npm ci --ignore-scripts
export PATH="$PWD/node_modules/.bin:$PATH"
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.128 --locked
npm test
```

The suite regenerates the [Todo fixture](fixtures/todo-lifecycle.itf.json), compares seeded histories across Rust and Wasm, and checks that both implementations report the same duplicate-ID failure.

| Command | What it does |
| --- | --- |
| `npm pack` | Build the npm archive with Wasm in the repository root |
| `npm run npm:smoke -- --browser` | Install the archive locally and test Node.js, TypeScript and Chrome |
| `npm run crate:smoke` | Package the Rust crate, install the CLI and test the generated app |
| `npm run test:playbook` | Check write permissions and retries across three drivers |
| `npm run test:apps` | Run seven scenarios across five apps and check each injected fault |
| `npm run oracle:browser` | Start Vite, then open `/examples/browser/` to compare Todo implementations |
| `npm run oracle:browser:test` | Check both outcomes in Chrome or Chromium. Set `CHROME_BIN` if needed |

To record design decisions next to your laws, see the optional [Ael example](examples/ael/README.md).

## Guides in Japanese

- [Full reference, including scheduling, mutation testing, caching and replay](GUIDE.ja.md)
- [npm package and browser setup](docs/npm.md)
- [Rust CLI and external drivers](docs/rust.md)
- [Inventory, booking, collaborative editing, optimistic updates and approvals](docs/apps.md)
- [Tenkei and E2E testing: replaying histories in existing browser tests](docs/e2e.md)
- [Playbook development workflow](docs/development.md)
- [TanStack Oracles compatibility and limits](docs/tanstack-compatibility.md)

## License

[MIT](LICENSE)
