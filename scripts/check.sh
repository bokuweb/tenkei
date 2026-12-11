#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

fixture=fixtures/playbook-revoked-replay.itf.json
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

quint test specs/playbook.qnt --match='^authorizedReplayTest$' --seed=1 --out-itf="$scratch/authorized.itf.json"
./scripts/generate-fixture.sh "$scratch/regenerated.json"
cmp "$fixture" "$scratch/regenerated.json"

CARGO_TARGET_DIR="$scratch/target" cargo build --locked
binary="$scratch/target/debug/tenkei"
"$binary" replay "$fixture"
node ts/replay.ts "$fixture" "$binary"
"$binary" replay "$scratch/authorized.itf.json"
node ts/replay.ts "$scratch/authorized.itf.json" "$binary"

check_fault() {
  label=$1
  shift
  status=0
  "$@" 2>"$scratch/$label.json" || status=$?
  if [ "$status" -ne 1 ]; then
    cat "$scratch/$label.json" >&2
    printf '%s\n' "Expected a comparison failure from $label, got exit $status." >&2
    exit 1
  fi
}

check_fault rust "$binary" replay "$fixture" --allow-revoked-replay
check_fault typescript node ts/replay.ts "$fixture" "$binary" --allow-revoked-replay
node --input-type=module - "$scratch/rust.json" "$scratch/typescript.json" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const [rust, typescript] = process.argv.slice(2).map((file) =>
  JSON.parse(readFileSync(file, "utf8")),
);
assert.deepEqual(rust, {
  law: "playbook.replay_requires_current_access",
  step: 3,
  field: "status",
  expected: 403,
  actual: 200,
});
assert.deepEqual(typescript, rust);
console.log("Rust and TypeScript reject the same authorization fault at step 3.");
JS
