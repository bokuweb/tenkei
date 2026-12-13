<h1 align="center">
  <img src="docs/logo.png" width="144" alt="Tenkei">
</h1>

Tenkei checks whether your application behaves as its [Quint](https://quint-lang.org/) specification predicts. Quint records commands and expected results in a JSON trace (ITF). A driver runs each command against your application. The same Rust code compares the results in native programs, Node.js and browsers via WebAssembly.

For example, if two customers try to reserve the last item and both succeed, Tenkei reports the first incorrect response.

```json
{"law":"stock.no_oversell","step":2,"path":"/accepted","expected":false,"actual":true}
```

## Try the stock example

Both versions include a recorded trace, so you can start without installing Quint. Run the Rust commands from the repository root. Each `init` command requires a new directory.

### Rust

```sh
cargo run --locked --bin tenkei -- init target/stock --path .
cargo run --manifest-path target/stock/Cargo.toml
```

Expect `stock.no_oversell passed (3 observations)`. The three observations cover initialization and two reservations. Open `target/stock/stock.qnt` to see the rule and `target/stock/src/main.rs` to see the implementation.

### Node.js and TypeScript

Start in an empty directory containing the local npm archive. The package includes Wasm and requires Node.js 24 or later. To build the archive from source, see [Build and test](#build-and-test).

```sh
npm init -y
npm install --save-dev ./tenkei-0.1.0.tgz
./node_modules/.bin/tenkei init stock
cd stock
npm install --save-dev ../tenkei-0.1.0.tgz
npm run replay
```

Expect `verified 2 steps (stock.no_oversell)`. The Node.js CLI counts commands after initialization. In `driver.js`, change `remaining > 0` to `remaining >= 0` and run `npm run replay` again. You should see the mismatch above. Revert the change before testing your own rule.

## Agent skills

Tenkei ships eight [skills](skills/) with the npm package and Rust crate. This checkout links them under `.agents/skills` and `.claude/skills`. In a Node project with Tenkei installed, run the following from the package root to add project-local links for Codex. Use `.claude` in place of `.agents` for Claude Code. The script preserves existing skills and requires symlink support.

```sh
node node_modules/tenkei/skills/tenkei-setup/scripts/link.mjs .agents
```

You can also open `node_modules/tenkei/skills/<name>/SKILL.md` directly. If you install the native binary with Cargo, use the skills from the matching source checkout.

| Skill | Example request |
| --- | --- |
| [`$tenkei-explore`](skills/tenkei-explore/SKILL.md) | Find a rule that would catch a duplicate reservation and show the shortest failing history. |
| [`$tenkei-setup`](skills/tenkei-setup/SKILL.md) | Connect this package to Tenkei and run a passing and failing example. |
| [`$tenkei-design`](skills/tenkei-design/SKILL.md) | Write a Vitest oracle for a rejected order that must leave stock intact. |
| [`$tenkei-quint`](skills/tenkei-quint/SKILL.md) | Model the inventory transitions and check a bounded invariant. |
| [`$tenkei-replay`](skills/tenkei-replay/SKILL.md) | Replay this recording offline and locate the first changed request. |
| [`$tenkei-prove`](skills/tenkei-prove/SKILL.md) | Check the Rust return value and inventory adjustment. |
| [`$tenkei-review`](skills/tenkei-review/SKILL.md) | Find a defect that could pass this oracle. |
| [`$tenkei-evaluate-review`](skills/tenkei-evaluate-review/SKILL.md) | Reproduce each review finding and verify the fixes. |

To try a skill without changing your application, run `node node_modules/tenkei/skills/tenkei-explore/scripts/stock.mjs`. The probe uses a temporary directory and reports the injected error at step 2, path `/accepted`.

## Connect your application

1. Define `command` and `observation` in each Quint state, including an initial reset. See the [Todo specification](specs/todo.qnt).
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

In Rust, use `tenkei::read_trace` to decode the steps and `tenkei::compare` to check the expected and observed sequences. See the [Rust driver](examples/todo.rs). For other languages, [the native CLI](docs/rust.md) can send a JSON command array to a subprocess and read its observations from standard output.

### Comparison rules

Step zero is the initial state. The first mismatch includes a JSON Pointer in `path`. An empty path refers to the entire observation. Array order matters. Object key order does not. A missing field differs from `null` and the corresponding `expected` or `actual` key is omitted from the report.

Use strings, booleans, records, lists and JavaScript-safe integers in the two trace fields. Tuples become arrays. Project sets and maps to ordered lists in Quint. For JavaScript-specific values, see the [data encoders](ts/data.ts).

## Explore failures

Complete the [build setup](#build-and-test) first. The campaign calls Quint from your shell, and the Oracles checks compile the Wasm module. Run these commands from the repository root.

The [Rust campaign](examples/campaign.rs) and [TypeScript campaign](examples/quint-campaign.ts) can reduce a failing history and replay it across runtimes. A model must supply fresh expectations for each shorter candidate. A recorded trace alone only covers its original commands.

```sh
cargo run --locked --example campaign -- fixtures/todo-lifecycle.itf.json target/todo-replay.json
cargo run --locked --example campaign -- --replay target/todo-replay.json
```

The [Todo tests](examples/todo.oracle.test.ts) use TanStack Oracles with Vitest and the Wasm comparator. Run `npm run oracle:check` to check compatibility, replay a seeded case and compare two mutation runs. A clean report covers the selected laws, inputs and mutations. It does not establish full API parity or prove correctness for every input.

## Build and test

Use macOS or Linux with Rust, Cargo, Node.js 24 or later and Python 3 with SQLite. The TLS tests use the OpenSSL CLI to create a temporary localhost certificate. The first Quint run may download its evaluator from GitHub Releases.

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

## Guides in Japanese

- [Full reference, including scheduling, mutation testing, caching and replay](GUIDE.ja.md)
- [npm package and browser setup](docs/npm.md)
- [Rust CLI and external drivers](docs/rust.md)
- [Inventory, booking, collaborative editing, optimistic updates and approvals](docs/apps.md)
- [Playbook development workflow](docs/development.md)
- [TanStack Oracles compatibility and limits](docs/tanstack-compatibility.md)

## TanStack Oracles, Quint and Anneal

Use `tenkei/oracles` with Vitest and `@tanstack/oracles@0.0.7` to keep the upstream exports and add [Quint checks](examples/oracles/stock.test.ts). Use `tenkei/oracles/route` for route helpers. Keep the upstream package for its CLI, static analysis and ESLint integration.

The optional `proof` setting runs the native `tenkei prove request.json` command before registering histories. It requires [Anneal](https://github.com/google/anneal/blob/main/docs/alpha.md) on x86-64 Linux and a supplied Rust program, Lean specification and proof. The returned receipt identifies the exact verified scope. A passing proof does not establish that an unrelated driver implements the Quint model.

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

### Prove a function generated by a procedural macro

`prove-expanded` builds a library with its dependencies enabled, extracts one function from rustc’s expanded source and checks that its compiler output matches the Cargo build. Anneal then proves the isolated function. The [example](examples/reservation/generated/src/lib.rs) calls an [external procedural macro](examples/reservation/policy/src/lib.rs) to generate the rule and uses a separate inventory adapter.

On Linux x86-64 with Anneal set up, run these commands from the repository root.

```sh
rustup toolchain install nightly-2026-08-21 --profile minimal
cargo build --locked --bin tenkei
cargo generate-lockfile --offline --manifest-path examples/reservation/generated/Cargo.toml
target/debug/tenkei prove-expanded \
  --manifest-path examples/reservation/generated/Cargo.toml \
  --proof-dir examples/anneal --function orders::can_reserve \
  --no-default-features --features prevent-duplicates
```

Use a trusted project. Cargo runs build scripts and procedural macros. It uses `--locked --offline --release --lib` for `x86_64-unknown-linux-gnu`, so fetch any missing dependencies first. Choose a non-generic free function that compiles on its own in Rust 2021. Provide a Lean proof for that function. The [regression test](scripts/check-anneal-expanded.mjs) checks a name collision, a change in macro hygiene, a disabled feature and a faulty macro.

The report contains the requested function path, Cargo feature flags, expanded source, the function’s printed MIR and an Anneal receipt. Tenkei compares the signatures and MIR bodies after removing the enclosing module path from the function name. This text comparison can detect changes in name binding. It does not prove compiler equivalence. **The Lean proof covers the isolated function only.** It leaves the macro implementation, external calls, callers and final binary outside the claim.

You can also select the public re-export with `--function confirm`. The report keeps `confirm` in `function` and records `orders::can_reserve` in `definition`. The receipt selects `can_reserve` because the isolated source keeps its original name. Tenkei omits `definition` when the two paths match.

In TypeScript, import `proveExpanded` from `tenkei/anneal` or pass the same object as `expandedProof` to `quintChecks`. The latter returns the report in `expansion`.

```ts
import { proveExpanded } from "tenkei/anneal";

const report = await proveExpanded({
  tenkei: "target/debug/tenkei",
  manifestPath: "examples/reservation/generated/Cargo.toml",
  proofDir: "examples/anneal",
  function: "orders::can_reserve",
});
console.log(report.receipt.status);
```

### Check a rule that calls another crate

[Checkout](examples/reservation/checkout/src/lib.rs) calls a public function generated by a procedural macro in another crate. Tenkei reads the optimized MIR of the caller and follows supported calls that rustc leaves in the program. This mode requires Kani 0.68.0 in addition to Anneal and the pinned nightly toolchain.

```sh
cargo install --locked kani-verifier --version '=0.68.0'
cargo kani setup
cargo generate-lockfile --offline --manifest-path examples/reservation/checkout/Cargo.toml
target/debug/tenkei prove-expanded \
  --manifest-path examples/reservation/checkout/Cargo.toml \
  --proof-dir examples/anneal --function accept --inline-scalar
```

Pass `inlineScalar: true` to `proveExpanded` in TypeScript. Choose a public function returning a Boolean. Tenkei supports a subset of decisions over booleans and fixed-width integers up to 64 bits. Direct calls can cross crates, including functions marked `#[inline(never)]`. If a re-export shortens a dependency path in the caller’s MIR, Tenkei compares matching dependency declarations with calls in the root crate’s LLVM IR. This check also applies when a shortened path matches a different function at the crate root. Extraction requires exactly one matching call target. For a runtime choice between named functions, use `--function dispatch` in the example above. The two branches assign different targets to a safe Rust function pointer. Tenkei follows the target selected by each branch.

The [checkout examples](examples/reservation/checkout/src/lib.rs) use inherent methods, trait methods and trait objects. Tenkei follows calls that survive optimization, including safe function pointers to methods. It checks the expanded implementation and requires a unique MIR body for the receiver type and method name. The struct and implementation can live in different modules of the selected crate. Generic methods require concrete arguments. A method can consume `self`, read fields through `&self` or update nested fields through `&mut self`.

Try `--function cart_route --inline-scalar` with the checkout manifest above. The `callees` report lists `Cart::decide` and both targets of its `fn(&Cart) -> bool` pointer. A duplicate selects `Cart::reject`. A new order selects `<Cart as Book>::pending`, which reads the stock flag and checks the duplicate flag again. The result must agree with the original Rust call in Kani and the reservation rule in Lean.

| Function | What the check exercises |
| --- | --- |
| `cart_shared` and `cart_update` | Direct calls to the `Book` implementation borrow the cart for reading and updating respectively. |
| `policy` | Each branch selects a different unit struct through `&dyn Policy`. |
| `order` | A method reads two flags stored in a different order from the function arguments. |
| `gate` | One branch borrows a constant gate and the other borrows a gate initialized from the input. |
| `twice` | A successful reservation prevents a second reservation through the same mutable trait object. |
| `after` | A shared method reads the cart after a mutable call. |
| `observe` | The caller checks both the duplicate flag and the nested stock flag after the call. |
| `optional` | A warehouse checks `Some(ready)` and rejects `None`. |
| `checked` | A warehouse reads a Boolean from `Ok` or a previous reservation count from `Err`. |
| `via_option` | A helper returns `Option<bool>`. The next helper propagates missing stock with `?`. |
| `via_result` | A helper converts missing stock to an error with `ok_or` and propagates it with `?`. |
| `via_record` | One helper constructs a stock record and another consumes it by value. |
| `via_count` | A helper returns a `u8` reservation count. The caller checks for zero. |

Helpers can pass and return supported scalars, named structs, `Option<T>` and `Result<T, E>` with scalar payloads. Tenkei follows each return path into the caller. For `?`, it tracks the compiler’s intermediate `ControlFlow` value and stops if it cannot establish a required `assume` condition on that path. The proof entry point must return a Boolean. To check an error path, make its effect visible in that result.

#### Structured inputs

Use `--function cart_owned`, `cart_shared` or `cart_update` to check a public function taking a `Cart`, `&Cart` or `&mut Cart`. Tenkei flattens public named fields in declaration order, descending into nested structs. Use non-generic structs with public named fields. Each struct must be constructible from another crate. A public re-export works even if the defining module is private. In these examples the two inputs are `cart.stock.ready` and `cart.duplicate`. Kani reconstructs the original cart from the same symbolic values it passes to the scalar function. By default, Tenkei checks the return value.

| Public argument | Inputs to the Lean specification, in order |
| --- | --- |
| `Option<T>` as in `stock_option` | Payload, then a Boolean that selects `None` when true. |
| `Result<T, T>` as in `stock_result` | Shared payload, then a Boolean that selects `Err` when true. |
| `Result<T, E>` with distinct types as in `stock_code` | Success payload, error selector, error payload. |

Use supported scalar types for the payloads. Each optional or result argument doubles the input cases. All cases share the 128-block budget. Inspect `equivalence.harness` to see the exact argument mapping.

The [Kani test](src/expanded.rs) also checks `inventory` with two `u32` fields. The bundled Lean specification takes two Boolean inputs. Supply a matching specification and proof for other signatures.

#### Check a field after a call

A reservation can return `true` even if the implementation forgets to clear the stock flag. Run a separate check for each field that should change when a reservation succeeds.

```sh
for field in 0.stock.ready 0.duplicate; do
  target/debug/tenkei prove-expanded \
    --manifest-path examples/reservation/checkout/Cargo.toml \
    --proof-dir examples/anneal --function cart_update \
    --inline-scalar --changed "$field" || exit 1
done
```

The first number selects a zero-based Rust argument before flattening. The path must end at a public Boolean or supported integer field of a struct passed by mutable reference. In TypeScript, set `inlineScalar: true` and `changed: "0.stock.ready"`. The report echoes the path in `changed`.

Kani compares the field before and after the call. Anneal proves that the reconstructed change predicate matches your specification. Here each flag must change exactly when stock was ready and the order was new. Run without `--changed` to check the return value separately.

#### Check a rule across modules

The [warehouse example](examples/reservation/checkout/src/warehouse.rs) defines its own `Stock`, `Cart` and `Book` alongside the namesakes at the crate root. The catalog exports `claim` as `reserve` and defines `Allocation` as `OnHand<Warehouse, 0>`. The zone number selects the implementation of `Supply`. Zone zero requires a registered warehouse with Boolean tracking state. It stores availability in `Stock<bool>`. Zone one uses a count and a byte flag. The prelude re-exports the catalog and exposes `Cart` as `Order`. Both the order module and its sibling implementation module import the prelude with `*`.

```sh
target/debug/tenkei prove-expanded \
  --manifest-path examples/reservation/checkout/Cargo.toml \
  --proof-dir examples/anneal --function warehouse::prelude::reserve \
  --inline-scalar --changed 0.allocation.available
```

With `--inline-scalar`, Kani calls the requested public path, `original::warehouse::prelude::reserve`. Tenkei reads MIR from `warehouse::orders::claim` and names the reconstructed decision `reserve`. Check `definition` for the MIR path and `receipt.scope.roots` for the decision name.

Kani builds `original::warehouse::orders::Cart` with `original::warehouse::prelude::Allocation`. Check these paths in `equivalence.harness`. Rust MIR identifies the same type as `warehouse::inventory::Stock<bool>`, which lives in a private module. Anneal proves that the availability flag changes exactly when stock was available and the order was new. To check the decision through a trait object, use `--function warehouse::orders::preview` and omit `--changed`.

Tenkei follows `crate`, `self`, `super`, renamed imports, glob imports and chained re-exports within the expanded crate. A `type` alias can name a supported scalar or record, including a method receiver. To resolve `<Warehouse as Supply<0>>::Item<Stock<Available>>`, Tenkei binds `W` to `Warehouse` and checks both `W: Registered` and `where W: Tracking<0, State = bool>`. It finds both implementations in the inventory module. The alias `Available` resolves to `bool`, so the field `Stock<Flag>::available` becomes a Boolean input to Kani.

Tenkei can resolve aliases and generic associated types with concrete types, lifetime arguments and integer or Boolean literals. An implementation parameter must appear directly as the receiver, a receiver type argument or a trait argument. Tenkei recognizes `Copy` for supported primitive scalars. Other bounds need a unique local implementation. Tenkei follows nested trait bounds and associated type equalities, including those in `where` clauses. It can flatten nested, named records with concrete type and const arguments and follow methods defined on a concrete specialization. Rust checks lifetimes before extraction.

#### Check a generic method at its call sites

In the warehouse example, `Stock::<bool>::can_take::<bool>` borrows the stock field and checks two flags. The receiver fixes `Flag`, and the method argument fixes `D`. Both implement the local `FlagValue` trait. The helper `matches` expects availability to be true and the duplicate flag to be false.

| Call in the report | Operand in `callees` | Operand in `specializations` |
| --- | --- | --- |
| `checkout::warehouse::inventory::matches::<bool, true>` | `const EXPECTED` | `const true` |
| `checkout::warehouse::inventory::matches::<bool, false>` | `const EXPECTED` | `const false` |

#### Select a generic entry point

Pass the type and const arguments directly to `prove-expanded` with `--inline-scalar`. Quote the path so the shell preserves the angle brackets.

```sh
target/debug/tenkei prove-expanded \
  --manifest-path examples/reservation/checkout/Cargo.toml \
  --proof-dir examples/anneal \
  --function 'warehouse::prelude::accept::<bool, false>' --inline-scalar
```

In TypeScript, use the same string for `function` and set `inlineScalar: true` in `proveExpanded`. The public name `accept` refers to `warehouse::inventory::decide`. Compare `mir` with `specialized_mir` to see how `T` becomes `bool` and `EXPECT_DUPLICATE` becomes `false`. Kani calls the public function with those arguments. Anneal checks the reconstructed `accept` against the reservation rule. Change `false` to `true` and the reconstruction still matches the code, but the rule fails because the function now requires a duplicate.

You can supply a Rust constant expression in braces. For example, use `--function 'warehouse::prelude::accept::<bool, { warehouse::prelude::is_retry(1 + 1) }>'` to check the retry policy. The compiler evaluates the public `const fn` and records `true` in `selected_item`. Check the exact request in `function`, the definition in `definition` and the evaluated arguments in `selected_item`. Rust may print a different module path for a re-export. The Kani harness uses `same_item` to require the requested and resolved function items to have the same type. A value that changes under `cfg!(kani)` stops the check before a proof.

Use trusted expressions and public paths from the crate root. The pinned compiler checks the entry point's bounds, including higher-ranked bounds and external traits. The resulting types and integer or Boolean values must fit the MIR reader. Calls inside the rule still require resolvable bodies. The local resolver cannot evaluate arbitrary expressions in helpers or follow arbitrary external trait implementations. Direct MIR reconstruction stops at destructor cleanup paths. For decisions with a small Boolean interface, use the synthesis mode below. The Lean proof covers the reconstructed decision for the selected calls. Other instantiations need their own check.

A named import takes precedence over glob imports. If two globs supply distinct declarations for the same name, use an explicit import. A restricted export such as `pub(crate) use` cannot supply a constructor for Kani.

#### Check an external trait call and a destructor

Use `--synthesize` when the public inputs are simple but the implementation contains operations the MIR reader cannot reconstruct. The [checkout](examples/reservation/checkout/src/lib.rs) passes a stock flag through `&mut dyn generated::Reserve`. On success a [guard in another crate](examples/reservation/generated/src/lib.rs) clears that flag in `Drop`.

```sh
target/debug/tenkei prove-expanded \
  --manifest-path examples/reservation/checkout/Cargo.toml \
  --proof-dir examples/anneal --function finalize --synthesize --changed 0.ready
```

Omit `--changed 0.ready` to check the return value separately. In TypeScript use `synthesize: true` in `proveExpanded` or the `expandedProof` option of `quintChecks`. Choose one of `--synthesize` and `--inline-scalar`.

1. Kani checks which outcomes are possible for each group of Boolean inputs. Inspect `synthesis.harness`, `synthesis.inputs`, `synthesis.prefixes` and `synthesis.outcomes`. The first input is the high bit. For stock and duplicate flags, the rows are `00`, `01`, `10`, `11`. Only `10` changes the stock flag.
2. Tenkei builds a Rust decision from these rows. A separate Kani harness compares that decision with the original function over symbolic inputs. An unreachable group, an ambiguous fully specified row, a failed assertion or an inconclusive result stops the proof.
3. Anneal checks the generated decision against the supplied Lean specification. Delete the guard's write in a scratch checkout. The return value still passes, but the field check now reports four false outcomes and fails the specification.

Use `--nonzero` to group **each** supported integer input by whether it is zero. Kani still explores its original type. A threshold such as `units > 1` gives both outcomes in the nonzero group and stops synthesis. You can combine `--delta 0.units=-1` with `--nonzero` on `ship` to check the exact update.

The result covers the selected observation under Kani's build configuration, assumptions and unwind bounds. It cannot establish arbitrary cleanup on panic, termination beyond those bounds or unrelated I/O effects. The `callees` map is empty in this mode because the checker uses Kani to execute calls symbolically.

#### Compare quantities and group inputs

The [online reservation rule](examples/reservation/checkout/src/lib.rs) takes a total, a reserved count and a duplicate flag. Knowing that both counts are nonzero does not tell you whether stock remains. Supply the comparison that defines availability.

```sh
target/debug/tenkei prove-expanded \
  --manifest-path examples/reservation/checkout/Cargo.toml \
  --proof-dir examples/anneal --function reserve_online --synthesize \
  --predicate 'arg0 > arg1' --predicate arg2
```

In TypeScript, set `synthesize: true, predicates: ["arg0 > arg1", "arg2"]`. Each predicate supplies one Boolean argument to the Lean rule, in order. The Kani harness keeps both counts as symbolic `u32` values. Inspect `equivalence.harness` to confirm the input order and the call to `subject::reserve_online(arg0 > arg1, arg2)`. Removing the second predicate makes the available row ambiguous. Disabling duplicate prevention produces a consistent table that fails the Lean rule.

Use `arg0`, `arg1` and so on in flattened field order. Predicates can combine integer or Boolean literals, comparisons, parentheses, `!`, `&&` and `||`. For a threshold use `--predicate 'arg0 > 1'`. Use predicates with `--synthesize` and omit `--nonzero`. Choose predicates that express the intended input meanings. Kani checks equivalence for that choice and Lean checks the resulting Boolean decision.

For up to seven Boolean inputs, each prefix is a complete row. For wider rules, Tenkei starts with the first three bits and splits a group only when Kani finds both outcomes. A prefix of `010` covers every input starting with those bits. Match each prefix to the outcome at the same index. The final harness checks the entire partition. If another split would exceed 128 groups, put decisive conditions first or combine flags in a predicate. No partial proof is returned.

#### Check both sides of a transfer

The [transfer example](examples/reservation/checkout/src/lib.rs) takes two mutable stock records. Both flags must change exactly when the source is full and the destination is empty. Run the field check once per argument.

```sh
for field in 0.ready 1.ready; do
  target/debug/tenkei prove-expanded \
    --manifest-path examples/reservation/checkout/Cargo.toml \
    --proof-dir examples/anneal --function transfer \
    --inline-scalar --changed "$field" || exit 1
done
```

The caller dispatches through `&mut dyn Relocate`. The implementation passes the records to `move_stock` in reverse order. A second helper borrows both records for reading. Tenkei tracks each write back to the original argument on each return path. Inspect `callees` for the resolved implementation and both helpers. This requires distinct tracked records and a resolvable call target. Arbitrary aliases and heap graphs remain outside this check.

#### Check an exact inventory adjustment

Use `--delta` when the amount matters. The [shipping example](examples/reservation/checkout/src/lib.rs) must subtract one unit on success and leave the quantity unchanged on rejection.

```sh
target/debug/tenkei prove-expanded \
  --manifest-path examples/reservation/checkout/Cargo.toml \
  --proof-dir examples/anneal --function ship --inline-scalar \
  --delta 0.units=-1 --nonzero
```

In TypeScript, pass `inlineScalar: true, delta: "0.units=-1", nonzero: true` to `proveExpanded`. Specify the signed amount as a decimal integer. Use a positive number for an increase. A check accepts one field and one of `--delta` or `--changed`.

- **Kani** calls the original function with a symbolic `u8` quantity and a Boolean duplicate flag. It widens both quantities to `i128` before subtracting, so wrapping from 0 to 255 fails the check. It also compares the return value with the reconstructed decision. A failed assertion stops the run before Anneal.
- **Anneal** proves the reconstructed decision against your Lean specification. With `--nonzero`, the selected quantity becomes a Boolean input to that decision. Kani passes `units != 0` and checks equivalence across the full integer range. The bundled specification then requires stock and a new order. The arithmetic assertion belongs to the Kani harness.

With `--inline-scalar`, use `--nonzero` only with `--delta` and a decision that treats every nonzero quantity alike. Omit it to keep the integer input and supply a matching Lean specification and proof.

#### Verification steps for MIR reconstruction

When calls remain, Tenkei asks Cargo for dependency MIR and checks that the caller still matches the original build. The `callees` field maps each resolved path to the original compiler MIR. For generic calls, `specializations` shows the MIR after Tenkei substitutes the arguments for that call. Tenkei rejects ambiguous or unavailable targets.

For a mutable trait object borrowed from a local struct, Tenkei tracks field updates separately on each branch. The proof covers the Boolean result. To check an update, include it in the result as `observe` does. This support does not extend to arbitrary aliases or heap graphs.

The `all_rules` and `recursive` examples check stock and duplicates using a loop and a recursive call, respectively. Tenkei evaluates fixed integer counters and reconstructs each reachable branch. It stops without a proof if reconstruction exceeds 24 nested calls or 128 block visits across all paths, or if counter arithmetic overflows. Kani checks the original traversal against the reconstructed decision. These checks do not establish termination for arbitrary loop bounds.

1. Tenkei recompiles the reconstructed function and requires both MIR bodies to yield the same decision. Compare `expanded_source` and `mir` with `source` and `isolated_mir`.
2. Kani compares the selected result of the original call with the reconstructed predicate for symbolic inputs. Inspect `equivalence.harness`. A mismatch stops the command before Anneal runs.
3. **Anneal proves the reconstructed function.** Check `receipt.scope.roots` for the selected function.

The Kani harness builds the original package as a path dependency in a temporary workspace. It requests the same package features, starts with a copy of the workspace lockfile and resolves offline. Workspace overrides, host configuration and `cfg(kani)` can affect this build. The comparison holds under Kani’s assumptions and bounds. The MIR reader, compiler, external effects and final binary remain outside the Lean proof.

### Check heap-backed code and external calls with Kani

For heap-backed Rust, install Kani 0.68.0 and run `./scripts/check-kani.sh`. The [inventory harnesses](examples/kani/inventory.rs) check four consecutive orders and each valid transition for two units and three order IDs. A third harness calls two macro-generated implementations through `&mut dyn Handler`. It checks that submitting the same ID twice returns `Accepted` and then `Replayed`, including when the handler retries internally. Use `tenkei kani path/to/Cargo.toml --harness module::name` or pass `kani: { tenkei, source, harness }` to `quintChecks`. Kani checks the specified bounds independently of Anneal.

To check the [same package](examples/reservation/stock/src/lib.rs) with its [adapter](examples/reservation/adapter/src/lib.rs) enabled, use Kani.

```sh
tenkei kani examples/reservation/stock/Cargo.toml --harness online_orders \
  --no-default-features --features online,safe-orders
```

The harness checks every pair of 32-bit unsigned counts and both values of the duplicate flag. [Run the regression checks](scripts/check-kani-features.sh) to see Kani catch a missing duplicate guard and a capacity error inside the dependency. The TypeScript `kani` option accepts `features` and `noDefaultFeatures` for Cargo manifests. The result reports the flags Tenkei passed to Cargo.

### Register checks in Vitest

For a project using Vitest, install `@tanstack/oracles@0.0.7`, `vitest@4`, `fast-check@4` and `@informalsystems/quint@0.33.1` alongside Tenkei. Keep a literal `owns` list in the test for `oracle-gaps`. The driver must reset its state for every history. Omit `proof` to run without Anneal.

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

Use the native executable path in `proof.tenkei`. Set `wholeCrate: true` to require crate scope. Tenkei runs a fresh verification, checks the receipt through Anneal and rejects tainted results. The inspector admits the `capture_alpha` Rust capture backend and the alpha semantics `mir_ast`, `mir_semantics` and `refinement`. It requires OS containment. Use trusted source and proof inputs. The native CLI returns 0 for success, 1 for a failed proof and 2 for setup, scope or receipt errors.

### Collect Rust runtime evidence

```sh
rustup component add llvm-tools-preview
cargo build --locked --bin tenkei
target/debug/tenkei collect target/stock-evidence --test compiled_law --exact empty --coverage
```

Run from one Cargo package with its lockfile. Choose `--lib` or `--test NAME`. The output directory must be new. Compiled tests report each executed `oracle_test!` registration, including calls generated by macros. Pass the resulting files to `tenkei gap --manifest target/stock-evidence/laws.json --law-tests target/stock-evidence/tests.json --output target/stock-gaps` with cargo-mutants 27.1.0 installed.

LLVM coverage records executed lines, including calls through trait objects. On Linux, add `--io` with `strace` installed to save file and network syscall counts for the test process and descendants. Counts include harness activity. Neither coverage nor counts infer every possible call target, replay I/O or change a law's declared ownership.

### Record and replay external I/O

Build this checkout to use the new commands. The npm CLI saves an ITF trace and its driver’s I/O together. Use global `fetch` and `WebSocket` inside the driver. Wrap other effects in `io.call`. Unwrapped operations can still run during playback.

```sh
./scripts/build-npm.sh
node npm/cli.js capture stock.no_oversell npm/template/stock.itf.json npm/template/driver.js stock.json
node npm/cli.js offline stock.json npm/template/driver.js
```

Use [a recording in Vitest](examples/oracles/recording.test.ts) or import `recordIO` and `replayIO` from `tenkei/io` in Node and browsers.

You can read a `fetch` response while the server is still sending it. The [stock example](examples/browser/websocket.html) reads the first event, sends a reservation over WebSocket and reads the next event from the same HTTP response. Replay checks the order of the reads and sends, including cancellations, and reproduces body errors. Read the body or cancel it inside the driver. For an open-ended feed, stop after a finite number of events. Tapes keep the bytes you read in memory.

In Node, a streaming POST can read a reply before closing the upload. The [duplex tests](ts/io.test.ts) send a byte, wait for the server to reply and then send the last byte. Replay checks the upload one chunk at a time and rejects changes when the driver finishes. Close the upload inside the driver.

Create WebSocket clients inside the driver and wait for them to close. Replay checks the URL, requested protocols, outgoing text or bytes and local close arguments. It delivers recorded events without opening a connection. The [browser example](examples/browser/websocket.html) and [offline tests](ts/io-websocket.test.ts) cover text, binary messages, connection failures and concurrent clients. Received data and remote close reasons are stored in the tape. Use test data. The adapter does not reproduce network timing, exact backpressure or custom WebSocket libraries.

For Node.js drivers, replace `capture` with `capture-node`. The same `offline` command detects the format and runs the current driver code. The [Node adapter](ts/node-io.ts) records these operations.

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
- Plain TCP clients and servers via `node:net` and UDP via `node:dgram`. Replay checks outgoing bytes and delivers incoming data without binding a port or contacting the peer. See the [offline tests](ts/node-channel.test.ts).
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

In TypeScript, pass `{ workerMemory: "messages" }` as the last argument to `recordNodeIO` and `replayNodeIO`, or set `workerMemory: "messages"` in [quintChecks](examples/oracles/recording.test.ts). Send the buffer or its views from the parent in `workerData` or `postMessage`. Make parent writes immediately before sending a request. Wait for the reply before reading the result. The worker must finish writing before replying and wait for the next request.

For a growing stock counter, create `const state = new Int32Array(new SharedArrayBuffer(4, { maxByteLength: 8 }))` in the parent. Pass `state` as `workerData`. In the worker, call `state.buffer.grow(8)`, write the second counter and reply. Read `state[1]` in the parent after the reply. The [installed CLI test](scripts/check-npm.sh) runs this example after deleting the worker file.

Playback checks the bytes and capacity at each send and restores the recorded length and bytes before each worker event. It grows the original buffer so length-tracking views see the new elements and fixed-length views keep their length. Changes to the maximum capacity or the length at a send cause drift.

**Recordings include the entire shared buffer**, even bytes outside a view. Use one buffer object per backing store and one live worker per store. Tenkei cannot detect aliases created with `structuredClone`. Avoid transferred ports on that worker, shared buffers in replies and parent-side `Atomics.wait` or `waitAsync`. Snapshots cannot reproduce races or thread scheduling.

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

## License

[MIT](LICENSE)
