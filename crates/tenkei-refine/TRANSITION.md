# Check reservation and billing transitions with Kani

These transition checks run with Rust and Kani. They require no Lean toolchain.
The [roadmap](ROADMAP.md#slean-の採用を見送る理由) records the toolchain decision and the evidence needed to revisit it.

Use a development build of [the collection fork](https://github.com/bokuweb/kani/tree/dfec42d8f99b89227d5a05dc1c7b7f32b8135b30)
with CBMC on PATH. From the Tenkei root, run

```sh
KANI_FORK="$(cd ../kani && pwd)" bash crates/tenkei-refine/check-transition.sh
```

The script copies the crates, fixtures and the fork's reservation example to
a temporary directory. It prints the directory so you can inspect each log.
The final failure messages are expected. The script exits successfully only
when every positive check passes and every negative control fails as expected.

## Use the core crate

[tenkei-refine-core](core/Cargo.toml) exports three macros and has no runtime
dependencies. [The checks crate](checks/Cargo.toml) consumes it by path.
Run the projection tests without Kani using
`cargo test --locked --manifest-path crates/tenkei-refine/core/Cargo.toml`.

Use one [refinement!](core/src/refinement.rs) invocation per module. Supply an
initial pair, an agreement predicate and two operations that take the same
input. Keep the reference operation independent of the implementation.
The macro checks the initial pair. For one step, it generates two states
and an input, assumes agreement, applies the optional `within` restriction,
then checks both the return values and the updated states.

Use [exact_map! and exact_set!](core/src/projection.rs) for key-value pairs and
optional IDs. They ignore order, skip absent IDs and reject duplicate expected
keys or IDs. They also reject missing entries, extra entries and wrong values.
The caller defines the mapping from model fields to expected contents.

## Interpret the checks

All six selected Kani harnesses use capacity two and unwind four.

| Subject | Checks | Coverage goals |
| --- | --- | --- |
| [Reservation](fixtures/reservation_refinement.rs) | Initial agreement and one request | 6 |
| [Reservation relation](fixtures/relation.rs) | Compare against the previous handwritten relation on arbitrary pairs | 2 |
| [Billing](fixtures/charge_refinement.rs) | Initial agreement and one request | 6 |
| Billing retries | Up to three sequential calls from an empty set | 5 |

Billing uses arbitrary u64 balances, IDs and amounts. The reference model
uses checked subtraction and two optional paid IDs. A full set still admits
duplicate IDs and unaffordable new requests. The one-step check excludes a
successful third distinct payment because the model cannot store its ID.
Removing this restriction must produce a capacity failure. Zero charges
consume an ID, and duplicate rejection takes priority over insufficient funds.

Native tests run 1,296 reservation histories and a five-request billing history
with standard collections. Negative controls change initial stock, duplicate
handling, inventory updates, recorded order IDs, the relation's uniqueness
check, the balance on duplicate payment and the stored payment ID. The eighth
control removes the billing capacity restriction.

These checks cover generated states and the listed sequential histories.
They do not establish arbitrary capacity, equivalence to standard collections,
or exactly-once effects at a payment provider.

See the [roadmap in Japanese](ROADMAP.md) for the next steps.
