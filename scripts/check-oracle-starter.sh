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
node_modules/.bin/tenkei init "stock app"
cd "stock app"
npm install --ignore-scripts --no-audit --no-fund --save-dev "../$archive"
node --no-experimental-require-module <<'JS'
const assert = require("node:assert/strict");
const packages = Object.keys(require("./package-lock.json").packages);
assert.deepEqual(packages.filter(name => name.startsWith("node_modules/")), ["node_modules/tenkei"]);
console.log("The starter installed only Tenkei.");
const route = require("tenkei/oracles/route");
assert.equal(route.oracleRouteOf(route.oracleFixedSeed(42)), "fixed seed");
console.log("CommonJS routes work without require(esm).");
JS
node --input-type=module <<'JS'
import assert from "node:assert/strict";
import * as route from "tenkei/oracles/route";
import { createRequire } from "node:module";
const common = createRequire(import.meta.url)("tenkei/oracles/route");
assert.equal(route.oracleRouteOf(common.oracleFixedSeed(42)), "fixed seed");
assert.equal(common.oracleRouteOf(route.oracleFixedSeed(42, { path: "0" })), "fixed history");
JS
cat >consumer.cts <<'TS'
import route = require("tenkei/oracles/route");
const label: route.OracleRoute = route.oracleRouteOf(route.oracleFixedSeed(42));
route.oracleRoute(label);
TS
"$root/node_modules/.bin/tsc" --strict --noEmit --target ES2022 --module NodeNext consumer.cts
(
  mkdir ordinary
  cd ordinary
  echo 'export const total = n => n + 1;' > price.js
  cat > price.test.js <<'JS'
import { test } from "node:test";
import assert from "node:assert/strict";
import { total } from "./price.js";
test("includes one fee", () => assert.equal(total(3), 4));
JS
  cat > mutations.json <<'JSON'
{"id":"omit-fee","source":"price.js","find":"n + 1","replace":"n","intent":"omit fee","author":"test"}
JSON
  ../node_modules/.bin/tenkei oracle-gaps --ordinary --daemon --seed 42 --mutants mutations.json --only authored:omit-fee
  ../node_modules/.bin/tenkei oracle-gaps --stop-daemon
  node --input-type=module <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const { results } = JSON.parse(readFileSync("gaps/results.json"));
assert.equal(results.length, 1);
assert.equal(results[0].outcome, "killed");
assert.match(results[0].laws[0], /includes one fee/);
assert.match(readFileSync("price.js", "utf8"), /n \+ 1/);
JS
)
node_modules/.bin/tenkei verify-laws --strict --require conformance --json >coverage.json
node --input-type=module <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const coverage = JSON.parse(readFileSync("coverage.json")).checks.conformance;
assert.equal(coverage.status, "passed");
assert.equal(coverage.detail[0].states.matched, 3);
assert.equal(coverage.detail[0].transitions.matched, 2);
JS
npm run conform
npm run lint
npm test
PATH="$root/node_modules/.bin:$PATH" npm run test:quint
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
sed '/^const id =/i\
import { configureOracles } from "tenkei/oracles"; configureOracles({ envPrefix: "SHOP" });
' stock.oracle.test.js > shop.test.js
SHOP_PROPERTY=stock.unknown SHOP_SEED=42 SHOP_PATH=0 SHOP_UNIT="random seed: generated" \
  node_modules/.bin/tenkei oracle-replay --env-prefix SHOP shop.test.js
(
  export SHOP_PROPERTY=stock.unknown SHOP_SEED=42 SHOP_PATH=0 SHOP_UNIT="random seed: generated"
  node_modules/.bin/tenkei oracle-replay shop.test.js
  export ORACLE_PROPERTY=stock.unknown ORACLE_SEED=42 ORACLE_PATH=0 ORACLE_UNIT="$SHOP_UNIT"
  code=0
  node_modules/.bin/tenkei oracle-replay shop.test.js >ambiguous.log 2>&1 || code=$?
  test "$code" = 2
  grep -q -- '--env-prefix' ambiguous.log
  code=0
  node_modules/.bin/tenkei oracle-replay --env-prefix ORACLE shop.test.js >mismatch.log 2>&1 || code=$?
  test "$code" = 1
  grep -q 'prefix mismatch' mismatch.log
  export SHOP_UNIT="fixed history: empty command"
  cat >expected.json <<'JSON'
{"version":1,"property":"stock.unknown","file":"shop.test.js","original":"","reduced":"",
 "witness":{"law":"stock.unknown","checkpoint":"invalid","difference":"accepted"}}
JSON
  node_modules/.bin/tenkei oracle-replay --env-prefix SHOP --expect-case expected.json shop.test.js
  sed 's/"reduced":""/"reduced":"changed"/' expected.json >changed.json
  code=0
  node_modules/.bin/tenkei oracle-replay --expect-case changed.json --env-prefix SHOP shop.test.js >changed.log 2>&1 || code=$?
  test "$code" = 1
  grep -q 'Replay input mismatch' changed.log
  sed 's/shop.test.js/other.test.js/' expected.json >other.json
  code=0
  node_modules/.bin/tenkei oracle-replay --env-prefix SHOP --expect-case other.json shop.test.js >other.log 2>&1 || code=$?
  test "$code" = 1
  grep -q 'Replay target mismatch' other.log
)
rm shop.test.js
if ORACLE_PROPERTY=stock.missing ORACLE_SEED=42 ORACLE_PATH=0 npm run oracle:replay >missing.log 2>&1; then
  echo "Replay accepted a missing property" >&2
  exit 1
fi
grep -q "never ran: stock.missing" missing.log
cp stock.oracle.test.js original.js
for change in budget authority invariant calibration missing; do
  case "$change" in
    budget) sed 's/runs: 20/runs: 1/' original.js ;;
    authority) sed 's/authority: "stock.qnt"/authority: "driver.js"/' original.js ;;
    invariant) sed '/invariants: /d' original.js ;;
    calibration) sed '/calibrations: \[{/,/^  }\],/d' original.js ;;
    missing) awk '/^oracleProperty\(/{if (++count == 2) exit} {print}' original.js ;;
  esac >stock.oracle.test.js
  if npm run verify:oracles >drift.log 2>&1; then
    echo "Verification accepted a changed law registration: $change" >&2
    exit 1
  fi
  case "$change" in
    authority|invariant) expected='requires a Quint authority' ;;
    *) expected='Law manifest' ;;
  esac
  grep -q "$expected" drift.log || { cat drift.log >&2; exit 1; }
done
mv original.js stock.oracle.test.js
echo 'Rejected reduced runs and changes to authority, invariants, calibration and registered laws.'
ORACLE_PROPERTY=stock.missing ORACLE_PATH=0 TENKEI_RUST=prove npm run verify:oracles
cp driver.js original.js
echo 'export function unchecked(quantity) { return quantity > 0; }' >>driver.js
if npm run verify:oracles >gap.log 2>&1; then
  echo "An untested function passed verification" >&2
  exit 1
fi
grep -q "Gap at driver.js" gap.log || { tail -40 gap.log >&2; exit 1; }
echo 'The seeded check rejected a surviving mutation in the untested function.'
mv original.js driver.js
if TENKEI_NATIVE= npm run prove >missing-native.log 2>&1; then
  echo "Proof ran without the native CLI" >&2
  exit 1
fi
grep -q 'Set TENKEI_NATIVE' missing-native.log
cp stock.oracle.test.js original.js
sed 's/proof: mode === "prove"/proof: false/' original.js >stock.oracle.test.js
if TENKEI_NATIVE="$root/target/debug/tenkei" npm run prove >no-proof.log 2>&1; then
  echo "Proof passed without a proof request" >&2
  exit 1
fi
grep -q 'Expected a direct Anneal crate receipt' no-proof.log
mv original.js stock.oracle.test.js
if TENKEI_NATIVE= npm run verify:model >missing-model.log 2>&1; then
  echo "Model check ran without the native CLI" >&2
  exit 1
fi
grep -q 'Set TENKEI_NATIVE' missing-model.log
if [ "${1:-}" = "--anneal" ] || [ "${1:-}" = "--model" ]; then
  export TENKEI_NATIVE="$root/target/debug/tenkei"
  export PATH="$root/node_modules/.bin:$PATH"
  cp stock.qnt original.qnt
  sed 's/else { remaining: 0, accepted: false }/else { remaining: 0, accepted: true }/' original.qnt >stock.qnt
  code=0
  npm run --silent verify:model >violation.json || code=$?
  test "$code" = 1 || { cat violation.json >&2; exit 1; }
  code=0
  node_modules/.bin/tenkei conform stock.no_oversell driver.js --spec stock.qnt --invariant noOversell --step reserve --max-steps 3 >automatic.json || code=$?
  test "$code" = 1
  mv original.qnt stock.qnt
  code=0
  node_modules/.bin/tenkei replay-counterexample stock.no_oversell violation.json driver.js >mismatch.log 2>&1 || code=$?
  test "$code" = 1
  node --input-type=module <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const report = JSON.parse(readFileSync("violation.json", "utf8"));
assert.equal(report.status, "violated");
const automatic = JSON.parse(readFileSync("automatic.json"));
assert.equal(automatic.model, "violated");
assert.equal(automatic.divergences[0].mismatch.step, 2);
assert.equal(automatic.divergences[0].mismatch.path, "/accepted");
assert.deepEqual(report.counterexample.states.map(s => s.command), ["start", "reserve", "reserve"]);
assert.deepEqual(JSON.parse(readFileSync("mismatch.log", "utf8")), {
  law: "stock.no_oversell", step: 2, path: "/accepted", expected: true, actual: false,
});
JS
  sed 's/const accepted = remaining > 0;/const accepted = true;/; s/if (accepted) remaining--;/if (remaining > 0) remaining--;/' driver.js >matching.js
  node_modules/.bin/tenkei replay-counterexample stock.no_oversell violation.json matching.js >matched.log
  grep -q 'invariant remains violated' matched.log
  code=0
  node_modules/.bin/tenkei conform stock.no_oversell matching.js --counterexample violation.json >conforming.json || code=$?
  test "$code" = 1
  node --input-type=module <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const report = JSON.parse(readFileSync("conforming.json"));
assert.equal(report.model, "violated");
assert.equal(report.matched, 1);
assert.equal(report.status, "failed");
JS
  echo 'Apalache caught a false success at zero stock. Wasm replay located the model and driver difference at step 2.'
  npm run --silent verify:model >model.json
  grep -q '"status":"verified"' model.json
  code=0
  node_modules/.bin/tenkei replay-counterexample stock.no_oversell model.json driver.js >missing-trace.log 2>&1 || code=$?
  test "$code" = 2
  grep -q 'Expected a violated Quint report' missing-trace.log
fi
if [ "${1:-}" = "--anneal" ]; then
  npm run verify >verified.log 2>&1 || { cat verified.log >&2; exit 1; }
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
