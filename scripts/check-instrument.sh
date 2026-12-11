#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cargo_target=${CARGO_TARGET_DIR:-"$PWD/target"}
cli="$cargo_target/debug/tenkei"
original="$cargo_target/debug/examples/todo"
duplicate=todo.duplicate.comparison
toggle=todo.toggle.comparison

mkdir -p "$scratch/examples/todo" "$scratch/fixtures"
cp Cargo.toml Cargo.lock "$scratch/"
cp examples/todo.rs "$scratch/examples/"
cp fixtures/todo-lifecycle.itf.json "$scratch/fixtures/"
ln -s "$PWD/src" "$scratch/src"

source=examples/todo/app.rs
"$cli" instrument --list "$source" > "$scratch/comparisons.json"
node --input-type=module - "$source" "$scratch" "$duplicate" "$toggle" <<'JS'
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [source, directory, duplicate, toggle] = process.argv.slice(2);
const lines = readFileSync(source, "utf8").split("\n");
const candidates = JSON.parse(readFileSync(join(directory, "comparisons.json"), "utf8"));
const select = (code, site) => {
  const matches = candidates.filter(({ line, operator }) => lines[line - 1].includes(code) && operator === "==");
  assert.equal(matches.length, 1);
  const [{ line, column }] = matches;
  return { line, column, site };
};
const plan = [
  select("if !allow_duplicate && duplicate", duplicate),
  select("Command::Toggle(id)", toggle),
];
writeFileSync(join(directory, "plan.json"), JSON.stringify(plan));
JS
"$cli" instrument --file "$source" --plan "$scratch/plan.json" --output "$scratch/$source"
cargo build --quiet --locked --manifest-path "$scratch/Cargo.toml" \
  --target-dir "$scratch/target" --example todo
"$cli" runtime-gap --site "$duplicate" --site "$toggle" --output "$scratch/mutation" -- \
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
const second = read("mutation/mutant-2/runtime.ndjson");
const { verdict, mutants } = read("report.json");
assert.equal(verdict, "passed");
assert.deepEqual(mutants.map((mutant) => mutant.verdict), ["caught", "caught"]);
assert.deepEqual(mutants.map((mutant) => mutant.evidence[0].witness.checkpoint), ["3", "2"]);
assert.deepEqual(mutants.map((mutant) => mutant.evidence[0].witness.path), ["/status", "/status"]);
assert.deepEqual(clean.observation, original.observation);
assert.notEqual(active.observation.digest, clean.observation.digest);
assert.notEqual(second.observation.digest, clean.observation.digest);
assert.notEqual(active.observation.digest, second.observation.digest);
assert.ok(active.sites[mutants[0].site].infections > 0);
assert.ok(second.sites[mutants[1].site].infections > 0);
console.log("Tenkei instrumented two Todo comparisons in one executable and caught each mutation using the Quint ITF.");
JS
