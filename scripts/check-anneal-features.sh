#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --bin tenkei
cli="${CARGO_TARGET_DIR:-target}/debug/tenkei"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/stock/src" "$scratch/adapter/src" "$scratch/proof"
cp examples/anneal/*.lean "$scratch/proof/"
cat > "$scratch/adapter/Cargo.toml" <<'TOML'
[package]
name = "adapter"
version = "0.1.0"
edition = "2021"
TOML
echo 'pub fn available() -> bool { true }' > "$scratch/adapter/src/lib.rs"
cat > "$scratch/stock/Cargo.toml" <<'TOML'
[package]
name = "stock"
version = "0.1.0"
edition = "2021"

[dependencies]
adapter = { path = "../adapter", optional = true }

[features]
default = ["online", "safe-orders"]
online = ["dep:adapter"]
safe-orders = ["prevent-duplicates"]
prevent-duplicates = []
TOML
cat > "$scratch/stock/src/lib.rs" <<'RS'
#[cfg(feature = "online")]
pub fn reserve_online(already_reserved: bool) -> bool {
    can_reserve(adapter::available(), already_reserved)
}

pub fn can_reserve(in_stock: bool, already_reserved: bool) -> bool {
    in_stock && (!cfg!(feature = "prevent-duplicates") || !already_reserved)
}
RS
cargo check --offline --manifest-path "$scratch/stock/Cargo.toml"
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
  error.code === 1 && JSON.parse(error.stdout).status === "proof_failed");
await assert.rejects(proveAnneal(request, options), error =>
  error.code === 2 && JSON.parse(error.stdout).status === "unsupported");
JS
echo 'Anneal proved the offline reservation rules, rejected the missing guard and refused the active dependency.'
