#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
work=$(mktemp -d)
echo "Results in $work"
uv run --no-project quota.py > "$work/postgres.jsonl"
cp quota.rs "$work/"
kani=${KANI_FORK:-../../../../kani}/scripts/kani
"$kani" --output-format terse "$work/quota.rs" 2>&1 | tee "$work/kani.log"
grep -qF '3 successfully verified harnesses, 0 failures' "$work/kani.log"
for count in 1 2 3; do
    grep -qF "$count of $count cover properties satisfied" "$work/kani.log"
done
