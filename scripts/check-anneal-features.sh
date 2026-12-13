#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --bin tenkei
cli="${CARGO_TARGET_DIR:-target}/debug/tenkei"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir "$scratch/proof"
cp examples/anneal/*.lean "$scratch/proof/"
for package in stock adapter; do
  mkdir "$scratch/$package"
  cp -R "examples/reservation/$package/src" "examples/reservation/$package/Cargo.toml" "$scratch/$package/"
done
cargo rustc --offline --manifest-path "$scratch/stock/Cargo.toml" -- --check-cfg 'cfg(kani)'
node --input-type=module - "$scratch" "$cli" <<'JS'
import assert from "node:assert/strict";
import { proveAnneal } from "./npm/anneal.ts";
const [, , dir, tenkei] = process.argv;
const request = { manifestPath: dir + "/stock/Cargo.toml", proofDir: dir + "/proof" };
const options = { tenkei, wholeCrate: true };
const offline = { ...request, noDefaultFeatures: true };
const verified = await proveAnneal({ ...offline, features: ["safe-orders"] }, options);
assert.equal(verified.status, "crate_verified");
assert.deepEqual(verified.configuration.cfg, ['feature="prevent-duplicates"', 'feature="safe-orders"']);
await assert.rejects(proveAnneal(offline, options), error =>
  error.code === 1 && JSON.parse(error.stdout).status === "proof_failed" && error.message.includes("proof_failed"));
await assert.rejects(proveAnneal(request, options), error =>
  error.code === 2 && JSON.parse(error.stdout).status === "unsupported");
JS
echo 'Anneal proved the offline reservation rules, rejected the missing guard and refused the active dependency.'
