# Verify committed state after each operation

## Run a local check

Use a disposable database. From the Tenkei root, choose a check.

| Command | Requirements | Evidence |
| --- | --- | --- |
| `bash crates/tenkei-refine/db/check.sh --sqlite` | Cargo and Python 3.10+ with SQLite | Six schedules each for roster changes (direct and HTTP) and document replacement (direct), with and without guards |
| `bash crates/tenkei-refine/db/check.sh --z3-only` | Same tools and uv | SQLite plus Z3 witnesses replayed on temporary PostgreSQL |
| `KANI_FORK="$(cd ../kani && pwd)" bash crates/tenkei-refine/db/check.sh --z3` | Same tools and [the Kani development build](../TRANSITION.md) with CBMC | Previous checks plus the Rust quota model and PostgreSQL examples |

Open `sqlite.jsonl` in the printed directory. Two doctors each check that another
doctor will remain on call before leaving. In four of six schedules, both check
before either leaves. Both leave if the application trusts those reads. A
conditional delete keeps one doctor on call in every schedule.

## Check for stale edits after document replacement

Open `sqlite-aba.jsonl` in the results directory. The [document check](sqlite_aba.py)
uses a fresh SQLite file per run. Two clients take two steps each. A reads
and edits a draft. B deletes it and creates another draft with the same key
and revision zero. A third connection reads the committed generation, revision,
and body after each step. The model checks those values and each client result.

In `A.read B.delete B.create A.edit`, the key and revision return to their
original values (the ABA problem). Matching only those fields lets A overwrite
B's new draft in 1 of 6 schedules. An atomic update that also matches the
generation has 0 violations in 6 schedules. It changes zero rows in the stale
case and one row when A reads and edits the replacement after B creates it.

This covers every order that preserves each client's two steps. The check
assumes distinct generations for the two drafts. It excludes overlapping SQL
statements and generation reuse.

## Replay HTTP responses against committed rows

The SQLite check runs the same roster operations twice with fresh databases.
One driver calls them directly. The other sends a POST for each step to a local
server on an ephemeral loopback port. An independent connection reads the
roster after each response. Both drivers must match the expected results at
every step, including the initial roster.

For `A.read B.read A.commit B.commit`, both reads allow departure.
After A leaves, an unconditional delete lets B leave too. The final response
is HTTP 200 and the roster is empty. With the conditional write, B receives
HTTP 409 with `left=false` and remains on call. Returning 200 for this
rejection fails the check even when the database contains the correct row.

The command prints the results directory. From that directory or the
extracted `quota-z3` CI artifact, take one line of `http-shift.jsonl` per
schedule you want to replay. For example, from the repository root with
`results` set to that directory, run

```sh
grep -m1 '"violation": true' "$results/http-shift.jsonl" |
  python3 crates/tenkei-refine/db/check_shift.py --replay
```

A successful replay reproduces the saved observations, including an expected
violation in the unguarded control. The checker also recomputes the expected
responses and roster. A missing step, changed response or unexpected write
fails the check. Replay creates a fresh fixture and uses only the recorded
order and guard setting as inputs. It never contacts an application URL
from the recording. This covers FIFO interleavings at request boundaries.
Requests do not overlap inside the server.

## Check your application

Add `crates/tenkei-refine/db` to `PYTHONPATH`. Import the standard-library-only
[replay API](db_replay.py) into a Python test. Each named operation can call
your application over HTTP, run a subprocess, or execute a transaction.

```python
from db_replay import verify_schedule

def check_shift(alice, bob, observer):
    return verify_schedule(
        ["A.read", "B.read", "A.commit", "B.commit"],
        {
            "A.read": alice.check_shift,
            "B.read": bob.check_shift,
            "A.commit": alice.leave_shift,
            "B.commit": bob.leave_shift,
        },
        read=observer.on_call,
        invariant=lambda event: len(event.state) >= 1,
    )
```

Use separate clients for the actors. Keep each client's earlier decision
until its commit. Wait for each step to finish. Read committed state from an
independent observer. Return plain values that Python can copy. The invariant
receives the step name, its outcome, and the state. The initial observation
has `step=None` and `outcome=None`.

A successful run returns the observations. A false predicate raises
`InvariantViolation` with the full `order` and the `trace` through the first
violation. Client and observer exceptions propagate. Convert an expected
conflict into an explicit return value in your adapter.

Start each order with fresh data. See [the SQLite example](sqlite_shift.py)
for replay of the orders in `orders.json`. The runner controls only the
boundaries you expose. It cannot pause a handler inside a single request.

## Replay a stale quota update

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

Run the PostgreSQL portion of the `quota-z3` CI job from the repository root.
It requires Cargo, Python 3, and uv. The script prints the results directory
and saves the Tenkei schedules in `orders.json`. The single-row replay writes
`z3.jsonl`. The [multi-row replay](#replay-write-skew-across-rows) writes
`allocations.jsonl`.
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

The single-row trace contains 36 runs across two inputs, six schedules, and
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

## Replay write skew across rows

[The allocation driver](allocations_z3.py) starts with an empty pool. Each
client reads the sum of all allocations in its own transaction. If the
request fits, the client inserts a receipt and an allocation under its own
key. A third connection checks both tables after each step.

Z3 minimizes the capacity, then A's and B's positive quantities. A requests
less than B so a swapped quantity is visible. Both requests fit individually.

| Case | Capacity | A | B | Expected result after a serializable retry |
| --- | ---: | ---: | ---: | --- |
| violation | 2 | 1 | 2 | Reject the second request |
| boundary | 3 | 1 | 2 | Accept the second request |
| wide | 2147483647 | 1 | 2147483647 | Reject the second request |

The driver uses the same six orders as the single-row check. Both clients
read zero before either commits in four orders. Under REPEATABLE READ,
both inserts commit in those orders. The total exceeds capacity for
`violation` and `wide`. Under SERIALIZABLE the second transaction fails with
SQLSTATE `40001`. Its receipt and allocation must both be absent before the
driver starts a fresh transaction and reads the sum again.

Run one case from the repository root. Use the saved `orders.json` from CI
in place of the generated file to reproduce an earlier run.

```sh
mkdir -p target
cargo run --quiet --locked --example quota_schedules > target/orders.json
uv run --no-project crates/tenkei-refine/db/allocations_z3.py --orders target/orders.json --case wide --index 1 --mode serializable
```

The full allocation trace covers 36 runs. It includes 144 scheduled steps
and 12 retries. The first line, `serialized_violation`, reports whether two
serial decisions can exceed capacity under exact integer arithmetic.
The driver adds the PostgreSQL sum and the request in Python. Narrowing
that addition to a wrapping signed 32-bit integer would admit the second
request in the wide case. The replay fixes the transaction boundaries
and excludes interference during retry.

## Replay on DynamoDB Local

Start DynamoDB Local in a separate terminal from its installation directory.

```sh
java -Djava.library.path=./DynamoDBLocal_lib -jar DynamoDBLocal.jar -inMemory -sharedDb -disableTelemetry -port 29385
```

Run both databases from the repository root. The driver uses local credentials,
connects to 127.0.0.1 and removes its temporary table after replay.

```sh
DYNAMODB_LOCAL_PORT=29385 bash crates/tenkei-refine/db/check.sh --z3-only
```

The driver replays the inputs and steps in the two PostgreSQL traces.
It reads each item with strong consistency and compares the result and
stored state after every step. The mode names identify the PostgreSQL
runs. They do not describe DynamoDB isolation levels.

| PostgreSQL mode | DynamoDB write |
| --- | --- |
| `unguarded` | Update without a condition |
| `check_only` | Compare the new value with the other stored field |
| `guarded` | Also check version and generation, then reread on conflict |
| `repeatable_read` | Decrement remaining capacity and create both records in one transaction |
| `serializable` | Also require the remaining capacity to match the earlier read, then reread on conflict |

The driver checks that receipt amounts match allocations and that the
remaining capacity plus allocations equals the original capacity.
For comparison it maps SQLSTATE `23514` to `condition_failed` and
`40001` to `conflict`. CI includes `dynamo.jsonl` in the `quota-z3`
artifact. To check the downloaded files with Python 3.10 or later, run
`python3 crates/tenkei-refine/db/check_trace.py DIRECTORY --dynamo`.

The replay fixes the order of the two clients. It does not exercise
AWS network failures, replication or simultaneous requests in flight.

## Replay a crash and a lost reply

Run the PostgreSQL check from the repository root with Cargo, uv and
Python 3.10 or later. Set `DYNAMODB_LOCAL_PORT` to compare it with a
[running DynamoDB Local instance](#replay-on-dynamodb-local).

```sh
bash crates/tenkei-refine/db/check.sh --outbox
DYNAMODB_LOCAL_PORT=29385 bash crates/tenkei-refine/db/check.sh --outbox
```

Tenkei inserts a process exit before or after each of three operations.
The worker commits a request for 3 of 10 units, applies the notification
at the receiver, then records delivery. Each test kills the application
worker at one boundary. The database stays up.

A new process retries the original request with the same ID. If the first
commit succeeded, the retry returns the stored quantity. Otherwise it
creates the receipt. Two more processes each try to deliver pending work.
Finally, the driver requests 4 units with the same ID and expects
`mismatch`. The stock must stay at 7 and the receipt must still say 3.

The table shows how many times the receiver applies the notification
after recovery. The zero and the two are required counterexamples.

| Worker exits | Direct send | Outbox | Outbox with receiver deduplication |
| --- | ---: | ---: | ---: |
| Before commit | 1 | 1 | 1 |
| After commit, before receipt by the receiver | 0 | 1 | 1 |
| After receipt, before delivery acknowledgement | 1 | 2 | 1 |
| After acknowledgement | 1 | 1 | 1 |

All modes commit the stock change and unique receipt together. The outbox
modes also store a pending flag on the receipt. The receiver uses a separate
write in the same database. Deduplication makes that write conditional on
the absence of a prior effect for the ID. This models a receiver that can
store its own effect atomically. It does not test an external provider,
concurrent workers or a database crash.

The CI job saves `outbox.json`, `pg-outbox.jsonl`, `dynamo-outbox.jsonl` and the lease traces below
in the `outbox` artifact. Each line records the order, mode, request ID,
step, reply and state. Check a downloaded artifact with these commands.

```sh
python3 crates/tenkei-refine/db/check_outbox.py DIRECTORY
cmp DIRECTORY/pg-outbox.jsonl DIRECTORY/dynamo-outbox.jsonl
cmp DIRECTORY/pg-leases.jsonl DIRECTORY/dynamo-leases.jsonl
cmp DIRECTORY/pg-renewals.jsonl DIRECTORY/dynamo-renewals.jsonl
cmp DIRECTORY/pg-clocks.jsonl DIRECTORY/dynamo-clocks.jsonl
cmp DIRECTORY/pg-bounds.jsonl DIRECTORY/dynamo-bounds.jsonl
cmp DIRECTORY/pg-recovery.jsonl DIRECTORY/dynamo-recovery.jsonl
```

## Replay a lease takeover

The same `check.sh --outbox` command also tests two delivery workers.
Worker A claims a pending receipt at logical time 10. Its lease expires
at 11. Tenkei interleaves A's delivery and acknowledgement with four
steps by B. B advances the clock to 11, tries to claim the receipt,
delivers if successful and acknowledges delivery.

Each claim increments the token and sets a deadline one tick ahead.
A guarded acknowledgement requires a pending receipt, a matching token
and a deadline strictly later than the current tick. Checking only the
deadline lets A use B's new deadline. Checking only the token lets A
acknowledge an expired lease before B takes over.

A delivery already in flight can reach the receiver after expiry.
The table counts schedules with each outcome among the 15 FIFO orders.

| Mode | Guard acknowledgement | Deduplicate at receiver | Stale acknowledgement accepted | Duplicate effect |
| --- | --- | --- | ---: | ---: |
| `no_fence` | No | Yes | 9 | 0 |
| `fence_only` | Yes | No | 0 | 14 |
| `guarded` | Yes | Yes | 0 | 0 |

The artifact includes `leases.json`, `pg-leases.jsonl` and
`dynamo-leases.jsonl`. Each replay checks the initial claim, all six steps
and a final attempt to reclaim the sent receipt. Two additional rows record
concurrent claims on separate connections at ticks 10 and 11. The check
requires one winner at each tick and ignores which worker wins. These
tests use a shared logical clock and a known receipt ID. They exclude
clock skew, queue discovery and lease renewal.

## Replay a lease renewal

The `--outbox` check also tests a worker that needs more time. A claims
the receipt at tick 10 with a deadline of 11. A asks for 14, repeats
that request, then an older request for 13 arrives. B advances the clock
to 11, tries to claim the receipt and completes delivery if it succeeds.
Tenkei enumerates the 20 ways to interleave these two sequences.

A renewal can only move the deadline forward on a pending receipt.
The guarded update also checks the token and requires the current
deadline to be strictly later than the supplied time. All conditions
apply in the same database write. The table counts orders where A
changed the deadline at each stage.

| Mode | Before expiry | Expired, before takeover | After takeover |
| --- | ---: | ---: | ---: |
| `token_only` | 10 | 6 | 0 |
| `deadline_only` | 10 | 0 | 6 |
| `guarded` | 10 | 0 | 0 |

The owner completes delivery, then tries to extend the sent receipt.
The check expects one notification and no further extension. Two
additional tests start a guarded renewal and a claim on separate
connections. Only renewal succeeds at tick 10. Only takeover succeeds
at tick 11. Both workers use the same logical time for each race.

The CI artifact includes `renewals.json`, `pg-renewals.jsonl` and
`dynamo-renewals.jsonl`. Each database records nine observations for
each of 60 runs and one for each race.

## Replay clock skew and delayed writes

Run `check.sh --outbox` to compare a worker's sampled time with a logical
tick stored on the receipt. A lease starts at tick 10 and expires at 11.
A second connection advances the tick to 11 before sampling, between
sampling and writing, or after the write. Each worker clock can be one
tick behind, aligned or one tick ahead.

For each order and offset, replay takeover, renewal and acknowledgement
on separate receipts. The sampled variant sends the earlier reading to
the database. The stored variant compares the tick and deadline in the
same conditional write. A takeover uses the same time source for its
new deadline. An observer reads back the receipt, stock and receiver
effect. Every run ends with a rejected attempt to turn the tick back to 10.

With aligned clocks, sampling at 10 and writing at 11 already produces
three different outcomes. The sampled variant rejects a valid takeover
and accepts an expired renewal and acknowledgement. Across all 27 pairs,
12 differ in outcome. One more pair accepts takeover in both variants
but sets different deadlines because the worker clock is fast.

The `outbox` artifact includes `clocks.json`, `pg-clocks.jsonl` and
`dynamo-clocks.jsonl`. Each trace contains five observations per run.
The stored tick is a test input. No wall clock drives it, and a stalled
tick could leave an expired worker in control.

## Recover with bounded time error

The `--outbox` check runs [seven Z3 checks](time_bounds.py) and reuses
the three clock orders for [recovery](bounds.py). The receipt clock
stalls at 10. The original lease expires at reference time 11.

If a separate clock reads `s`, its absolute error is at most `E`, and
the write takes at most `D` ticks after sampling, the write occurs in
`[s - E, s + E + D]`. Use the upper endpoint for renewal and completion.
It must be strictly before expiry. Use the lower endpoint for takeover.
It must reach expiry. If the interval straddles expiry, neither side
can safely proceed on that sample.

At reference time `deadline + 2E`, even a slow clock gives a lower
endpoint at least as large as the deadline. A fresh lease starting
at that endpoint needs at least `2E + D + 1` integer ticks to remain
valid at the write. This covers acquisition only. It assumes a pending
receipt, no intervening renewal and a worker that retries.

The replay sets both bounds to one tick. The nine control runs use only
the stalled receipt clock. Four renewals or acknowledgements succeed
after expiry. Six receipts remain pending at tick 13 and need the clock
to resume at 14. The 27 other runs keep that clock stalled throughout.
A slow successor retries at 12 and 13. It holds the lease by 13 in every
run. Its seven-tick lease runs from 11 to 18, so a fast sample at 14
with an upper endpoint of 17 still permits completion. Receiver
deduplication keeps one effect even when the first delivery arrived.

The artifact includes `time-bounds.json`, `pg-bounds.jsonl` and
`dynamo-bounds.jsonl`. In the replay traces a null offset selects the
stalled clock. The numeric offsets apply to the first sample. Later
attempts use the slow and fast extremes described above. The model
assumes the bounds hold. Z3 finds counterexamples if either bound is
exceeded by one tick. The tests do not measure production clock error
or guarantee that a database accepts a write within a fixed time.

## Pause and resume lease writes

The `--outbox` check replays a monitor reporting loss and recovery of
the clock error bound. Each receipt starts in clock epoch 1. A pause
moves it to 2 and recovery moves it to 3. Even epochs block lease writes.
A monitor advances the epoch only if the previous value still matches.
This epoch tracks clock changes independently of the lease token that
identifies the worker.

Tenkei interleaves sampling and applying a write with pause and resume
in six orders. The worker tries a claim, renewal or acknowledgement.
The `current_only` control replaces the sample's epoch with the latest
one just before writing. The `sample_epoch` check keeps the original
epoch and compares it in the same conditional write as the lease change.

Both approaches block writes while paused. After recovery, the control
accepts three requests sampled before the pause and three sampled during
it. The original epoch blocks all six. The test then repeats both monitor
messages and retries pending work with a fresh sample. Every run ends
with one receiver effect, including cases where delivery preceded the
pause. Four additional races send the same transition from two connections
over two pause and resume cycles. Only one update may succeed per race.

The artifact includes `recovery.json`, `pg-recovery.jsonl` and
`dynamo-recovery.jsonl`. Each trace records nine observations for each
of 36 runs plus four race results. The monitor is scripted. The check
starts protecting a receipt when its pause commits. It does not detect
clock faults or propagate a pause across multiple receipts.
