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
for skill in skills/*/SKILL.md skills/*/agents/openai.yaml skills/*/scripts/*.mjs skills/*/scripts/*.sh skills/*/references/*.md; do
  cmp "$skill" "$crate/$skill"
done
(
  cd "$scratch"
  installer="$crate/skills/tenkei-setup/scripts/link.sh"
  for folder in .agents .claude; do
    sh "$installer" "$folder"
    test -z "$(sh "$installer" "$folder")"
    for file in "$crate"/skills/*/SKILL.md; do
      cmp "$file" "$folder/${file#"$crate"/}"
    done
  done
  mkdir -p conflict/.agents/skills/tenkei-setup
  cd conflict
  if sh "$installer" .agents; then exit 1; fi
  test ! -L .agents/skills/tenkei
)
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
