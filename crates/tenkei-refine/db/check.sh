#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if (( $# > 1 )) || [[ $# == 1 && $1 != --sqlite && $1 != --z3 && $1 != --z3-only && $1 != --outbox ]]; then
    echo "usage: $0 [--sqlite|--z3|--z3-only|--outbox]" >&2
    exit 2
fi
work=$(mktemp -d)
echo "Results in $work"
if [[ ${1:-} == --outbox ]]; then
    if [[ -n ${GITHUB_OUTPUT:-} ]]; then
        echo "outbox=$work" >> "$GITHUB_OUTPUT"
    fi
    uv run --no-project time_bounds.py > "$work/time-bounds.json"
    for scenario in outbox leases renewals clocks bounds recovery; do
        if [[ $scenario == bounds ]]; then
            args=(--orders "$work/clocks.json")
        else
            cargo run --quiet --locked --example quota_schedules -- "--$scenario" > "$work/$scenario.json"
            args=(--orders "$work/$scenario.json")
        fi
        if [[ $scenario != outbox ]]; then
            args+=("--$scenario")
        fi
        uv run --no-project outbox.py "${args[@]}" > "$work/pg-$scenario.jsonl"
        if [[ -n ${DYNAMODB_LOCAL_PORT:-} ]]; then
            uv run --no-project outbox.py "${args[@]}" --port "$DYNAMODB_LOCAL_PORT" > "$work/dynamo-$scenario.jsonl"
            cmp "$work/pg-$scenario.jsonl" "$work/dynamo-$scenario.jsonl"
        fi
    done
    python3 check_outbox.py "$work"
    exit 0
fi
if (( $# )); then
    if [[ -n ${GITHUB_OUTPUT:-} ]]; then
        echo "results=$work" >> "$GITHUB_OUTPUT"
    fi
    cargo run --quiet --locked --example quota_schedules > "$work/orders.json"
    python3 -m unittest test_db_replay test_shift
    python3 sqlite_shift.py < "$work/orders.json" > "$work/sqlite.jsonl"
    python3 sqlite_aba.py < "$work/orders.json" > "$work/sqlite-aba.jsonl"
    python3 check_shift.py < "$work/sqlite.jsonl" > "$work/http-shift.jsonl"
    python3 check_shift.py --replay < "$work/http-shift.jsonl" | cmp "$work/http-shift.jsonl" -
    if [[ $1 == --sqlite ]]; then
        exit 0
    fi
    uv run --no-project quota_z3.py --orders "$work/orders.json" > "$work/z3.jsonl"
    uv run --no-project allocations_z3.py --orders "$work/orders.json" > "$work/allocations.jsonl"
    if [[ -n ${DYNAMODB_LOCAL_PORT:-} ]]; then
        uv run --no-project dynamo_z3.py --results "$work" --port "$DYNAMODB_LOCAL_PORT" > "$work/dynamo.jsonl"
        python3 check_trace.py "$work" --dynamo
    else
        python3 check_trace.py "$work"
    fi
    if [[ $1 == --z3-only ]]; then
        exit 0
    fi
fi
uv run --no-project quota.py > "$work/postgres.jsonl"
cp quota.rs "$work/"
kani=${KANI_FORK:-../../../../kani}/scripts/kani
"$kani" --output-format terse "$work/quota.rs" 2>&1 | tee "$work/kani.log"
grep -qF '3 successfully verified harnesses, 0 failures' "$work/kani.log"
for count in 1 2 3; do
    grep -qF "$count of $count cover properties satisfied" "$work/kani.log"
done
