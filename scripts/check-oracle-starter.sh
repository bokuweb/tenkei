#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
root=$PWD
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
archive=$(npm pack --ignore-scripts --silent --pack-destination "$scratch")
cd "$scratch"
printf '%s\n' '{"private":true}' > package.json
npm install --ignore-scripts --no-audit --no-fund "./$archive"
node_modules/.bin/tenkei init --oracles "stock app"
cd "stock app"
npm install --ignore-scripts --no-audit --no-fund --save-dev "../$archive"
npm run lint
npm test
npm run test:rust
npm run test:record
test ! -e .tenkei/failures
cp driver.js original.js
sed 's/remaining > 0/remaining >= 0/' original.js >driver.js
if npm run test:record >fault.log 2>&1; then
  echo "A double reservation passed the recorded oracle" >&2
  exit 1
fi
failure=$(find .tenkei/failures -name '*.json' -print | head -1)
test -n "$failure"
code=0
node_modules/.bin/tenkei offline "$failure" driver.js >offline.log 2>&1 || code=$?
test "$code" = 1
grep -q '"path":"/accepted"' offline.log
mv original.js driver.js
node_modules/.bin/tenkei offline "$failure" driver.js
echo 'The recorded oracle replayed the double reservation and passed with the restored driver.'
npm run replay
ORACLE_PROPERTY=stock.unknown ORACLE_SEED=42 ORACLE_PATH=0 ORACLE_UNIT="random seed: generated" npm run oracle:replay
if ORACLE_PROPERTY=stock.missing ORACLE_SEED=42 ORACLE_PATH=0 npm run oracle:replay >missing.log 2>&1; then
  echo "Replay accepted a missing property" >&2
  exit 1
fi
grep -q "never ran: stock.missing" missing.log
npm run gaps -- --seed 42
node --input-type=module <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const report = JSON.parse(readFileSync("gaps/results.json", "utf8"));
assert.equal(report.provisional, false);
assert.deepEqual(report.nondeterministic, []);
assert.deepEqual(report.excluded, []);
assert.ok(report.results.length > 0);
for (const result of report.results) {
  assert.equal(result.outcome, "killed", result.id);
  assert.ok(result.laws.length > 0);
}
JS
if TENKEI_NATIVE= npm run prove >missing-native.log 2>&1; then
  echo "Proof ran without the native CLI" >&2
  exit 1
fi
grep -q 'Set TENKEI_NATIVE' missing-native.log
if [ "${1:-}" = "--anneal" ]; then
  export TENKEI_NATIVE="$root/target/debug/tenkei"
  npm run prove >verified.log 2>&1 || { cat verified.log >&2; exit 1; }
  cat verified.log
  grep -q 'crate_verified' verified.log
fi
sed 's/in_stock && !already_reserved/in_stock/; s/, already_reserved: bool/, _already_reserved: bool/' proof/lib.rs >policy.rs
mv policy.rs proof/lib.rs
npm run test:rust
echo 'The one-unit Quint history passed with the duplicate guard removed.'
if [ "${1:-}" = "--anneal" ]; then
  if npm run prove >failed.log 2>&1; then
    echo "Anneal accepted a missing duplicate guard" >&2
    exit 1
  fi
  grep -q 'proof_failed' failed.log || { cat failed.log >&2; exit 1; }
  echo 'The direct Anneal proof caught the missing duplicate guard.'
fi
