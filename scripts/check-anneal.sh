#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cargo build --locked --bin tenkei
cli="${CARGO_TARGET_DIR:-target}/debug/tenkei"
cargo anneal init --standalone --proof-dir "$scratch/zero"
request="$scratch/zero/request.json"
cp examples/stock/remaining.rs "$scratch/zero/lib.rs"
sed -i 's/"zero"/"sold_out_remaining"/' "$request"
"$cli" prove "$request" > "$scratch/verified.json"
grep -q 'selected_unit_verified' "$scratch/verified.json"
export PATH="$PWD/node_modules/.bin:$PATH"
ANNEAL_REQUEST="$request" node --test examples/oracles/stock.test.ts
code=0
"$cli" prove "$request" --crate > "$scratch/scope.json" || code=$?
test "$code" = 2
grep -q 'selected_unit_verified' "$scratch/scope.json"
sed -i 's/^    0$/    1/' "$scratch/zero/lib.rs"
code=0
"$cli" prove "$request" > "$scratch/rejected.json" || code=$?
test "$code" = 1
grep -q 'proof_failed' "$scratch/rejected.json"
echo 'Anneal verified sold_out_remaining and rejected the changed return value.'
