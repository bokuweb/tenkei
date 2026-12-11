#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cargo_target=${CARGO_TARGET_DIR:-"$PWD/target"}
cli="$cargo_target/debug/tenkei"
original="$cargo_target/debug/examples/todo"
site=todo.duplicate.comparison

mkdir -p "$scratch/examples/todo" "$scratch/fixtures"
cp Cargo.toml Cargo.lock "$scratch/"
cp examples/todo.rs "$scratch/examples/"
cp fixtures/todo-lifecycle.itf.json "$scratch/fixtures/"
ln -s "$PWD/src" "$scratch/src"

source=examples/todo/app.rs
line=$(awk '/if !allow_duplicate && duplicate/ { print NR }' "$source")
column=$(awk '/if !allow_duplicate && duplicate/ { print index($0, "==") }' "$source")
"$cli" instrument --file "$source" --line "$line" --column "$column" \
  --site "$site" --output "$scratch/$source"
cargo build --quiet --locked --manifest-path "$scratch/Cargo.toml" \
  --target-dir "$scratch/target" --example todo
"$cli" runtime-gap --site "$site" --output "$scratch/mutation" -- \
  "$scratch/target/debug/examples/todo" --runtime-comparison > "$scratch/report.json"
TENKEI_ORACLE_RUNTIME_FILE="$scratch/original.ndjson" \
  "$original" --runtime-comparison

node --input-type=module - "$scratch" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const directory = process.argv[2];
const read = (path) => JSON.parse(readFileSync(join(directory, path), "utf8"));
const original = read("original.ndjson");
const clean = read("mutation/clean/runtime.ndjson");
const active = read("mutation/mutant-1/runtime.ndjson");
const [mutant] = read("report.json").mutants;
assert.equal(mutant.verdict, "caught");
assert.equal(mutant.evidence[0].witness.checkpoint, "3");
assert.equal(mutant.evidence[0].witness.path, "/status");
assert.deepEqual(clean.observation, original.observation);
assert.notEqual(active.observation.digest, clean.observation.digest);
assert.ok(active.sites[mutant.site].infections > 0);
console.log("Tenkei instrumented a Todo comparison and caught its mutation using the Quint ITF.");
JS
