#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --bin tenkei
cli="${CARGO_TARGET_DIR:-target}/debug/tenkei"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/stock/src" "$scratch/proof"
cargo anneal skill --example --profile v2 > "$scratch/example.md"
node --input-type=module - "$scratch" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const dir = process.argv[2];
const example = readFileSync(dir + "/example.md", "utf8");
for (const [name, path] of [["lib.rs", "stock/src/lib.rs"], ["Spec.lean", "proof/Spec.lean"], ["Proof.lean", "proof/Proof.lean"]]) {
  const section = example.split("## `" + name + "`")[1];
  const code = section?.split("```")[1]?.split("\n").slice(1).join("\n");
  if (!code) throw Error("Missing Anneal example file " + name);
  writeFileSync(dir + "/" + path, code.replaceAll("load_u32", "read_remaining"));
}
JS
printf '%s\n' '[package]' 'name = "stock"' 'edition = "2021"' 'version = "0.1.0"' > "$scratch/stock/Cargo.toml"
printf '\npub fn log_order(sink: &dyn Fn()) { sink() }\n' >> "$scratch/stock/src/lib.rs"
prove() {
  "$cli" prove --manifest-path "$scratch/stock/Cargo.toml" --proof-dir "$scratch/proof" --select read_remaining
}
prove > "$scratch/verified.json" || { head -c 3000 "$scratch/verified.json"; exit 1; }
sed -i 's/unsafe { \*p }/unsafe { *p ^ 1 }/' "$scratch/stock/src/lib.rs"
code=0
prove > "$scratch/rejected.json" || code=$?
node --input-type=module - "$scratch" "$code" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const [, , dir, code] = process.argv;
const result = JSON.parse(readFileSync(dir + "/verified.json", "utf8"));
assert.equal(result.status, "selected_unit_verified");
assert.deepEqual(result.scope.roots, ["read_remaining"]);
assert.ok(result.assumptions.some(line => line.startsWith("experimental Profile v2 MIR semantics")));
assert.equal(code, "1");
assert.equal(JSON.parse(readFileSync(dir + "/rejected.json", "utf8")).status, "proof_failed");
JS
echo 'Anneal verified the selected pointer load under its caller obligations and rejected a modified value.'
