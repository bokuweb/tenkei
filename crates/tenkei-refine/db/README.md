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
