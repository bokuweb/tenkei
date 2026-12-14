# Check a reservation transition with Kani

Use a development build of [the collection fork](https://github.com/bokuweb/kani/tree/dfec42d8f99b89227d5a05dc1c7b7f32b8135b30)
with CBMC on PATH. From the Tenkei root, run

```sh
KANI_FORK="$(cd ../kani && pwd)" bash crates/tenkei-refine/check-transition.sh
```

The script copies the fork's reservation example into a temporary directory.
It runs 1,296 native histories against standard collections, then invokes Kani
on two generated checks and one comparison with the previous handwritten
relation. All three use capacity-two collections and unwind 4. The script
requires eight coverage goals. It changes initial stock, disables duplicate
rejection, skips decrementing stock and records a wrong ID in separate copies.
A fifth copy drops the duplicate-ID check in the relation itself.
Each change must fail at the intended assertion. The script prints the log directory.

Use one `refinement!` invocation per module. Supply the initial pair, the
relation between implementation and model states, and two operations that
take the same input. Keep the specification independent of the implementation.
The macro checks the initial pair. It also chooses arbitrary states and input,
assumes the states agree, then compares both outputs and checks agreement again.

The reservation model records one optional accepted ID per product. It excludes
a single ID owning both products. Five coverage goals exercise the two sales,
two duplicate cases and a stock rejection. A sixth checks the precondition is
satisfiable. The proof covers generated states and a single sequential step.
It does not establish arbitrary capacity, equivalence to standard collections,
or completeness of the state generator.

## Define the expected contents

Use [exact_map! and exact_set!](fixtures/projection.rs) inside the relation.
Pass key-value pairs for the map and optional IDs for the set. The checks
ignore order, skip absent IDs and reject duplicate expected keys or IDs.
They also reject missing entries, unexpected entries and wrong values.
The caller defines how each model field maps to the expected contents.

[The comparison check](fixtures/relation.rs) evaluates the handwritten
and shared checks on the same arbitrary pair of states. It makes no agreement
assumption and requires both matches and mismatches to be reachable.

See the [roadmap in Japanese](ROADMAP.md) for the next application and limits.
