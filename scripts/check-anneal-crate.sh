#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cargo build --locked --bin tenkei
cli="${CARGO_TARGET_DIR:-target}/debug/tenkei"

"$cli" prove examples/anneal/request.json --crate > "$scratch/verified.json" || {
    cat "$scratch/verified.json" >&2
    exit 1
}

cp -R examples/anneal "$scratch/fault"
sed 's/in_stock && !already_reserved/in_stock || already_reserved/' examples/anneal/lib.rs > "$scratch/fault/lib.rs"
code=0
"$cli" prove "$scratch/fault/request.json" --crate > "$scratch/rejected.json" || code=$?
node --input-type=module - "$scratch" "$code" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const [, , dir, code] = process.argv;
const verified = JSON.parse(readFileSync(`${dir}/verified.json`, "utf8"));
assert.equal(verified.status, "crate_verified");
assert.equal(verified.scope.kind, "crate");
assert.equal(code, "1");
const rejected = JSON.parse(readFileSync(`${dir}/rejected.json`, "utf8"));
assert.equal(rejected.status, "proof_failed");
JS
echo 'Anneal verified the reservation crate and rejected double booking.'
