#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cargo build --locked --bin tenkei
cli="${CARGO_TARGET_DIR:-target}/debug/tenkei"
out="$scratch/observations"
"$cli" collect "$out" --test compiled_law --exact empty --coverage "$@"
if [ "${1:-}" = "--io" ]; then
  grep -Eq 'open(at|at2)?$' "$out/io.txt"
fi
node --input-type=module - "$out" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const read = name => readFileSync(process.argv[2] + "/" + name, "utf8");
assert.deepEqual(JSON.parse(read("tests.json")).bindings, [
  {law: "stock.empty", package: "tenkei", target: "compiled_law", test: "empty"},
]);
assert.deepEqual(JSON.parse(read("laws.json")).laws[0].owns, ["src/lib.rs#compare"]);
const records = read("coverage.lcov").split("end_of_record");
const stock = records.find(record => record.includes("/examples/stock/remaining.rs"));
assert.ok(stock);
assert.match(stock, /^DA:\d+,[1-9]/m);
JS
if "$cli" collect "$out" --test compiled_law; then exit 1; fi
if "$cli" collect "$scratch/nothing" --test compiled_law --exact missing; then exit 1; fi
test ! -e "$scratch/nothing"
