---
name: tenkei-prove
description: Verify a Rust rule with Tenkei, Kani and Anneal. Use for selecting proof scope, checking mutable fields or integer deltas, diagnosing MIR failures and interpreting Lean receipts.
---

# Verify a Rust rule

Write the claim first. Separate the return value, state after the call and any external effects. Choose a trusted project because Cargo may run build scripts and macros. Use the native Tenkei binary. The Node CLI has a different command set.

## Select the check

1. If the claim concerns application histories, start with Quint and the real driver. A Rust proof is optional.
2. For supported Rust with a matching Lean specification and proof, use `tenkei prove --manifest-path PATH --proof-dir DIR --select NAME`. Use `--crate` only for an explicit crate claim. Inspect roots, instantiations, exclusions, features and taint in the receipt.
3. For behavior outside Anneal’s supported subset, use `tenkei kani path/to/Cargo.toml --harness module::name` against the original implementation. Report the inputs, assumptions and bounds. Preserve failures and counterexamples. Never replace a failed proof with a passing bounded check.
4. Use experimental `prove-expanded` only for a claim about an isolated function or reconstructed decision. Review the generated source and its correspondence to the original call before relying on the result.

## Report each result

In TypeScript, pass the requested `proof`, `kani` or `expandedProof` to `quintChecks`. Use `runRustChecks` from `tenkei/oracles` for Rust alone. Print `console.table(rustChecks)` from the result. Keep the original receipt or harness with the report.

For `prove-expanded`, read `proof_subject` and `receipt.status` together. Report an `isolated_function` proof as applying to the extracted function. For a `reconstructed_decision`, report the Lean proof of the generated code separately from Kani’s `bounded_comparison` of one observation. A failed comparison produces no proof receipt. Do not infer crate coverage from either row.

## Check behavior across a call or destructor

Choose `--synthesize` for a public Boolean rule whose implementation Kani supports but direct MIR reconstruction cannot follow. With `--nonzero`, every integer input contributes a zero or nonzero flag. Reject a projection when both outcomes are possible for the same fully specified row. A missing or unreachable group also stops the proof.

For quantities, run `--function reserve_online --synthesize --predicate 'arg0 > arg1' --predicate arg2`. Check the flattened argument types and order in `equivalence.harness`. Look for two symbolic `u32` counts followed by the duplicate flag. Compare the predicates with the meaning of each Lean input. Remove the duplicate flag and expect an ambiguous row. Restore it and use `--no-default-features` to verify that Lean catches the disabled duplicate guard. Use either explicit predicates or `--nonzero`.

Read `synthesis.prefixes` alongside `synthesis.outcomes`. For more than seven conditions, a short prefix covers every suffix. Check that the prefixes are ordered and cover all bit patterns exactly once. If refining a mixed group would exceed 128 groups, move decisive flags earlier or group them with `&&` or `||`. Always check the independent equivalence result.

Run `--function finalize --synthesize --changed 0.ready` on the checkout example below. Inspect the first Kani harness in `synthesis.harness`. Read `synthesis.inputs` with the first input as the high bit. Expect `synthesis.outcomes` to be `[false, false, true, false]`. Inspect the second harness in `equivalence.harness` for the comparison with `subject::finalize`, then check the receipt. In a scratch copy, remove `*self.0 = false;` from `Commit::drop` in the generated dependency. Repeat with and without `--changed 0.ready`. Expect the return rule to pass, the changed field to be false on every row and the field specification to fail. Report the selected observation and Kani bounds. Keep conclusions about panic paths and unrelated effects separate.

## Exercise a mutation

In the Tenkei checkout on Linux, use the pinned toolchain and installed proof tools from the README. Check a shipment with two inputs, whether inventory is nonzero and whether the request is a duplicate.

```sh
cargo build --locked --bin tenkei
cargo generate-lockfile --offline --manifest-path examples/reservation/checkout/Cargo.toml
target/debug/tenkei prove-expanded \
  --manifest-path examples/reservation/checkout/Cargo.toml \
  --proof-dir examples/anneal --function ship --inline-scalar \
  --delta 0.units=-1 --nonzero
```

The field path starts with the zero-based argument index before flattening. Kani checks the signed difference after widening the operands and requires zero change on rejection. It checks all values of the original quantity against the Boolean abstraction. Omit `--nonzero` and supply a matching integer specification if the decision depends on quantity thresholds.

For a Boolean update, use `--function cart_update --inline-scalar --changed 0.stock.ready` with the same manifest and proof directory. This verifies when the flag changes. Verify the return separately without `--changed`. Use one selector per run.

For a transfer between two mutable records, run `--function transfer --inline-scalar --changed 0.ready` and repeat with `1.ready`. Inspect `callees` for the resolved `Relocate` implementation, `move_stock` and `can_transfer`. The helper takes the destination first. The selectors still follow the public signature. Delete the destination write in a scratch copy and check that the destination proof fails even if the source check passes.

To verify a runtime choice of methods, run `--function cart_route --inline-scalar` with the checkout manifest. Check `callees` for `Cart::decide`, `Cart::reject` and `<Cart as Book>::pending`. In a scratch copy, make `reject` return true. Kani should still match the modified source to its reconstruction. The unchanged Lean specification should reject it. If several MIR bodies match one receiver and method name, extraction stops before either check.

For a re-exported rule, compare `function`, `definition`, the MIR header and `receipt.scope.roots`. A direct extraction of `confirm` from the generated example keeps `orders::can_reserve` as its definition and `can_reserve` as its proof root. When `definition` is absent, use `function` as the MIR path. For a shortened external call in MIR, check the full name in `callees`. Check that the root crate’s LLVM IR names one matching call target. A shorter path can also name an unrelated function at the dependency root.

For a rule split across modules, use `--function warehouse::prelude::reserve --inline-scalar --changed 0.allocation.available`. Check that Kani calls `original::warehouse::prelude::reserve`, MIR starts at `warehouse::orders::claim` and the receipt selects the reconstructed `reserve`.

Read the full type paths in `equivalence.harness`. Expect `original::warehouse::prelude::Allocation` in the harness. Follow `Allocation` to `OnHand<Warehouse, 0>` in the catalog. Expand it to `<Warehouse as Supply<0>>::Item<Stock<Available>>`. In `rules`, check the zone and both bounds on `W`. Find `impl Registered for Warehouse` and `impl Tracking<0> for Warehouse` in `inventory`. Verify that `State` is `bool` as required by the `where` clause. Look for `warehouse::inventory::Stock<bool>` in MIR and `Stock::<bool>` at construction in `preview`. Zone one would select `u32` and `u8`.

For a generic entry point, use `--function 'warehouse::prelude::accept::<bool, false>' --inline-scalar`. Verify the requested function in `equivalence.harness` and the compiler-selected arguments in `selected_item`, the definition `warehouse::inventory::decide` in `mir`, the resolved arguments in `specialized_mir` and the root `accept` in the receipt. Repeat with `true` in the second position. Expect Kani to match the new implementation and Anneal to reject the duplicate policy. With `u8` in the first position, expect extraction to stop because the example only implements `FlagValue` for `bool`. Report the exact arguments checked.

To check a constant expression, replace `false` with `{ warehouse::prelude::is_retry(1) }`. Expect `selected_item` to end in `::decide::<bool, false>`. Repeat with `is_retry(1 + 1)` and expect a failed Lean proof after Kani passes. Try `{ cfg!(kani) }` and check that the harness fails to compile at `same_item`. Do not report that case as a counterexample. Use trusted expressions only. Rust checks bounds on the selected function. Inspect each remaining callee separately for unresolved traits or unsupported MIR.

For a generic method called by the rule, use the warehouse preview example. Find `Stock::<bool>::can_take::<bool>` in `callees` and compare the same key in `specializations`. Check the receiver parameter `Flag` and method parameter `D` separately. Both should resolve to `bool`. Inspect the two `matches` calls. Their compiler MIR uses `const EXPECTED`, while their specialized bodies use `const true` for availability and `const false` for duplicates. In a scratch copy change `matches::<D, false>` to `matches::<D, true>`. Run the `preview` proof with the original specification and verify rejection. Report which instantiations the check exercised.

When diagnosing a projection, list the receiver, trait arguments and associated type arguments separately. Check that each implementation parameter binds directly to the receiver or a trait argument. Trace every bound to a unique local implementation and compare any required associated types. For nested records, substitute field types before comparing them to MIR. Rust can omit trailing default arguments such as `U = bool` in `Pair<T, U>`. Report unresolved bounds, const expressions and competing matches before claiming a proof.

The inventory module is private. Check the implementation module in `callees`. If extraction fails, verify that another crate can build the record through a public path. A private field or `#[non_exhaustive]` prevents construction even with a public alias. If two globs expose different types under one name, import the intended type explicitly and check the resulting path again.

Inspect `equivalence.harness`, status, selected roots, features, exclusions and taint reasons. A failed Kani comparison stops before a Lean receipt. A rejected MIR extraction is an unsupported case. A Lean failure may indicate a broken proof or a broken rule. In a scratch copy, remove one stock write and verify the expected failure stage. Keep the original spec unchanged. Report precisely which functions, inputs and side effects were covered.
