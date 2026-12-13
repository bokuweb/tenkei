#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --bin tenkei
cli="${CARGO_TARGET_DIR:-target}/debug/tenkei"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/stock/src" "$scratch/proof"
cp examples/anneal/*.lean "$scratch/proof/"
printf '%s\n' '[package]' 'name = "stock"' 'edition = "2021"' 'version = "0.1.0"' > "$scratch/stock/Cargo.toml"
cat > "$scratch/stock/src/lib.rs" <<'RS'
pub fn can_reserve<const PREVENT_DUPLICATES: bool>(in_stock: bool, already_reserved: bool) -> bool {
    in_stock && (!PREVENT_DUPLICATES || !already_reserved)
}
RS
prove() {
  "$cli" prove --manifest-path "$scratch/stock/Cargo.toml" --proof-dir "$scratch/proof" \
    --instantiate "{\"path\":\"can_reserve\",\"args\":[\"$1\"]}"
}
prove true > "$scratch/verified.json" || { head -c 2500 "$scratch/verified.json"; exit 1; }
code=0
prove false > "$scratch/rejected.json" || code=$?
node --input-type=module - "$scratch" "$code" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const [, , dir, code] = process.argv;
const receipt = JSON.parse(readFileSync(dir + "/verified.json", "utf8"));
assert.equal(receipt.status, "selected_unit_verified");
assert.deepEqual(receipt.scope.roots, []);
assert.deepEqual(receipt.scope.instantiations, [{ path: "can_reserve", args: ["true"] }]);
assert.equal(code, "1");
assert.equal(JSON.parse(readFileSync(dir + "/rejected.json", "utf8")).status, "proof_failed");
JS
echo 'Anneal verified can_reserve::<true> and rejected can_reserve::<false> against the same proof.'
