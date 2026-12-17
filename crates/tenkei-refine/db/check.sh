#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if (( $# > 1 )) || [[ $# == 1 && $1 != --z3 && $1 != --z3-only ]]; then
    echo "usage: $0 [--z3|--z3-only]" >&2
    exit 2
fi
work=$(mktemp -d)
echo "Results in $work"
if (( $# )); then
    if [[ -n ${GITHUB_OUTPUT:-} ]]; then
        echo "results=$work" >> "$GITHUB_OUTPUT"
    fi
    cargo run --quiet --locked --example quota_schedules > "$work/orders.json"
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
