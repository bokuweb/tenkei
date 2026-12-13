#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --bin tenkei
cli="${CARGO_TARGET_DIR:-target}/debug/tenkei"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
for package in stock adapter; do
  mkdir "$scratch/$package"
  cp -R "examples/reservation/$package/src" "examples/reservation/$package/Cargo.toml" "$scratch/$package/"
done
node --input-type=module - "$scratch" "$cli" <<'JS'
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { runRustChecks } from "./npm/rust-checks.ts";
import { verifyKani } from "./npm/kani.ts";
const [, , dir, tenkei] = process.argv;
const check = { tenkei, source: dir + "/stock/Cargo.toml", harness: "online_orders" };
const explicit = { ...check, noDefaultFeatures: true, features: ["online", "safe-orders"] };
const violation = error => error.code === 1 && JSON.parse(error.stdout).status === "failed"
  && error.stderr.includes('Failed Checks: "online order violates capacity or uniqueness"');
const { rustChecks } = await runRustChecks({ kani: check });
assert.deepEqual(rustChecks, [{
  backend: "kani", subject: "bounded_harness", status: "verified", detail: "online_orders",
}]);
assert.equal((await verifyKani(explicit)).status, "verified");
await assert.rejects(verifyKani({ ...explicit, features: ["online"] }), violation);
const path = dir + "/adapter/src/lib.rs";
writeFileSync(path, readFileSync(path, "utf8").replace("total > reserved", "total >= reserved"));
await assert.rejects(verifyKani(check), violation);
JS
echo 'Kani verified the online Cargo dependency and caught both a missing guard and an overbooking bug in the adapter.'
