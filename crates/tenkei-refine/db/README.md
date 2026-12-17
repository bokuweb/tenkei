# Replay a stale quota update

From the Tenkei root, run the database check with uv and Python 3.12.

```sh
uv run --no-project crates/tenkei-refine/db/quota.py > quota.jsonl
```

The script starts a temporary PostgreSQL server using pgserver, creates one
schema per case and removes the cluster on exit. It takes no database URL.
Two autocommit connections read the same row before either writes. A third
connection reads the committed state after each operation. The order is
deliberate and requires no sleeps. Each JSON line includes the operation,
expected and observed outcome, and expected and observed row.

Both writers start with 4 units used out of 10. A lowers the limit to 5.
B tries to raise usage to 8 based on the old limit. Each change is valid
against the initial row. Together they violate `0 <= used <= capacity`.

| Case | Expected observation |
| --- | --- |
| partial | Reject a lower limit of 3, negative usage and a null limit. Accept a limit of 4. |
| unguarded | Without a check or version guard, both writes commit and leave 8 of 5 used. |
| check_only | The database rejects the second update with SQLSTATE 23514. |
| blind_retry | Without a check, refreshing the version alone allows 8 of 5 used. |
| forward | B sees a conflict. Revalidation rejects usage of 8. |
| reverse | A sees a conflict. Revalidation rejects the limit of 5. |
| compatible | Revalidation allows B to use exactly 5. |
| recreate | A stale request cannot update a replacement with the same ID and version. |

The two invalid rows are intentional controls. The script fails if either
control stops reproducing the bug or a protected case changes unexpectedly.

## Check the Rust model too

With a [Kani development build](../TRANSITION.md) and CBMC on PATH, run

```sh
KANI_FORK="$(cd ../kani && pwd)" bash crates/tenkei-refine/db/check.sh
```

The script prints a directory containing the PostgreSQL trace and Kani log.
[The Rust model](quota.rs) checks individual integer patches, a pair of
initially valid writes followed by a retry, and stale generations. It treats
version overflow as a rejected write. Nulls are covered only by PostgreSQL.

The two checks are independent. Kani does not execute the SQL. The replay
covers selected read and commit orders, not simultaneous lock acquisition,
arbitrary transaction histories, or external notifications.

## Generate conflicting updates with Z3

Run the same check as the `quota-z3` CI job from the repository root.
It requires Cargo, Python 3, and uv. The script prints the results directory
and saves the Tenkei schedules in `orders.json` and observations in `z3.jsonl`.
CI uploads these files as the `quota-z3` artifact, including partial traces on failure.

```sh
bash crates/tenkei-refine/db/check.sh --z3-only
```

Use `--z3` to include the fixed PostgreSQL examples and Kani checks.
Running without arguments keeps the original checks and does not install Z3.

Two clients read the same row. One lowers the limit and the other increases
usage. Each change must be legal against the original row. Z3 minimizes
the initial usage, initial limit, new limit, and new usage in that order.

| Case | Initial usage and limit | New limit | New usage | Retry after conflict |
| --- | --- | --- | --- | --- |
| Over limit | 0 of 1 | 0 | 1 | Reject the second edit |
| Exactly full | 0 of 2 | 1 | 1 | Accept the second edit |

[Tenkei](../../../examples/quota_schedules.rs) enumerates the six ways
to interleave A's read and limit change with B's read and usage change.
Each client reads before it writes. The driver rejects missing, repeated,
or invalid schedules before it selects a single order.

In two serial orders the second client sees the first update. It rejects
an invalid change before SQL. In four overlapping orders both clients read
the initial state. The unguarded writes then violate the limit for the
over-limit input. A database constraint rejects the second update with
SQLSTATE `23514`. A version check detects a stale snapshot for either
input. The retry revalidates the new row without a database constraint.

The full trace contains 36 runs across two inputs, six schedules, and
three protection modes. Each run has four steps. Eight runs add a retry.
The trace checker requires all runs and their steps, including the four
intentional violations. The first JSON line reports the symbolic result.

### Replay one failure

Use the saved schedule file and the `index`, `case`, and `mode` fields of
the failing JSON line. To generate the schedules again and replay the order
where both clients read before A commits first, run the following commands.

```sh
mkdir -p target
cargo run --quiet --locked --example quota_schedules > target/orders.json
uv run --no-project crates/tenkei-refine/db/quota_z3.py --orders target/orders.json --index 1 --case violation --mode guarded
```

The replay recomputes minimized inputs using the pinned solver. A retry
runs immediately after the conflict.

The fixed example exceeds the limit by three. A faulty retry that permits
one extra unit still rejects it. The generated case exceeds the limit by
one and exposes that error.

The symbolic check covers nonnegative PostgreSQL integer values and one
pair of edits with no intervening writer during retry. An unsatisfiable
violation query applies to the arithmetic model. The PostgreSQL replay
checks concrete inputs. Neither result establishes equivalence between
the model and arbitrary SQL.

### Reproduce the missed off-by-one error

From the repository root, run the following commands in a shell. They
change only a temporary copy. The fixed examples pass. The generated
case must fail at `B.retry` with 1 unit used and a limit of 0.

```sh
(
  set -eu
  tmp=$(mktemp -d)
  cargo run --quiet --locked --example quota_schedules > "$tmp/orders.json"
  cd crates/tenkei-refine/db
  cp quota_z3.py "$tmp/"
  sed 's/candidate.used <= candidate.capacity:/candidate.used <= candidate.capacity + 1:/' quota.py > "$tmp/quota.py"
  uv run --no-project "$tmp/quota.py" > "$tmp/fixed.jsonl"
  if uv run --no-project "$tmp/quota_z3.py" --orders "$tmp/orders.json" --index 1 --case violation --mode guarded > "$tmp/generated.jsonl"; then
    exit 1
  fi
  tail -1 "$tmp/generated.jsonl" | grep -F '"step": "B.retry"' |
    grep -F '"actual": ["updated", {"used": 1, "capacity": 0,'
)
```
