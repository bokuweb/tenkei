#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export PATH="$PWD/node_modules/.bin:$PATH"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$PWD/target"}
cargo package --locked --allow-dirty
version=$(cargo pkgid | sed 's/.*[@#]//')
crate="$CARGO_TARGET_DIR/package/tenkei-$version"
test -f "$crate/Cargo.toml"
test ! -e "$crate/node_modules"
for skill in skills/tenkei-*/SKILL.md skills/tenkei-*/agents/openai.yaml skills/tenkei-*/scripts/*.mjs; do
  cmp "$skill" "$crate/$skill"
done
cargo install --quiet --offline --locked --root "$scratch/tools" --path "$crate"
"$scratch/tools/bin/tenkei" --version
"$scratch/tools/bin/tenkei" init "$scratch/stock" --path "$crate"
cd "$scratch/stock"
cargo run --quiet --offline
# Compile the Cargo integration test exactly as published in the crate README.
mkdir tests
cp stock.itf.json tests/
awk '/^```rust$/ { example=1; next } example && /^```$/ { exit } example' "$crate/README.md" > tests/stock.rs
grep -q 'fn no_oversell()' tests/stock.rs
cargo test --offline --locked
node --input-type=module <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import assert from "node:assert/strict";
const file = "src/main.rs";
writeFileSync(file, readFileSync(file, "utf8").replace("remaining > 0", "remaining >= 0"));
const result = spawnSync("cargo", ["run", "--offline", "--locked", "--quiet"], { encoding: "utf8" });
assert.equal(result.status, 1, result.stderr);
assert.deepEqual(JSON.parse(result.stderr), {
  law: "stock.no_oversell", step: 2, path: "/accepted", expected: false, actual: true,
});
console.log("Packaged Tenkei caught an oversell in the generated Rust app.");
JS
