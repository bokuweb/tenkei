#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

fixture=fixtures/todo-lifecycle.itf.json
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$PWD/target"}

./scripts/generate-fixture.sh "$scratch/regenerated.itf.json"
cmp "$fixture" "$scratch/regenerated.itf.json"
node examples/generate.ts "$scratch" 1

cargo test --locked
cargo build --locked --example todo --example campaign
./scripts/build-wasm.sh
binary="$CARGO_TARGET_DIR/debug/examples/todo"
wasm_dir="$CARGO_TARGET_DIR/tenkei-wasm"
node --test ts/replay.test.ts ts/campaign.test.ts ts/quint.test.ts

replay_both() {
  "$binary" "$1"
  node examples/replay.ts "$1" "$wasm_dir"
}

replay_both "$fixture"
node examples/campaign.ts "$fixture" "$wasm_dir"
"$CARGO_TARGET_DIR/debug/examples/campaign" "$fixture" "$scratch/replay.json"
"$CARGO_TARGET_DIR/debug/examples/campaign" --replay "$scratch/replay.json" > "$scratch/replayed.json"
node examples/quint-campaign.ts "$wasm_dir" "$fixture" "$scratch/wasm-replay.json"
node examples/quint-campaign.ts "$wasm_dir" --replay "$scratch/replay.json" > "$scratch/wasm-replayed.json"
"$CARGO_TARGET_DIR/debug/examples/campaign" --replay "$scratch/wasm-replay.json" > "$scratch/native-replayed-wasm.json"
for trace in "$scratch"/run*.itf.json; do
  replay_both "$trace"
done

check_fault() {
  label=$1
  shift
  status=0
  "$@" >"$scratch/$label.stdout" 2>"$scratch/$label.json" || status=$?
  if [ "$status" -ne 1 ]; then
    cat "$scratch/$label.json" >&2
    printf '%s\n' "Expected a comparison failure from $label, got exit $status." >&2
    exit 1
  fi
}

check_fault rust "$binary" "$fixture" --allow-duplicate
check_fault typescript node examples/replay.ts "$fixture" "$wasm_dir" --allow-duplicate
node --input-type=module - "$scratch/rust.json" "$scratch/typescript.json" "$scratch/replay.json" "$scratch/replayed.json" \
  "$scratch/wasm-replay.json" "$scratch/wasm-replayed.json" "$scratch/native-replayed-wasm.json" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const [rust, typescript, artifact, replayed, wasmArtifact, wasmReplayed, nativeReplayedWasm] = process.argv.slice(2).map((file) =>
  JSON.parse(readFileSync(file, "utf8")),
);
assert.deepEqual(rust, {
  law: "todo.unique_ids",
  step: 3,
  path: "/status",
  expected: "duplicate",
  actual: "added",
});
assert.deepEqual(typescript, rust);
assert.equal(artifact.witness.checkpoint, "duplicate.add");
assert.ok(artifact.reduced.commands.length < artifact.original.commands.length);
assert.deepEqual(replayed, { ...rust, step: 2 });
assert.deepEqual(wasmArtifact, artifact);
assert.deepEqual(wasmReplayed, replayed);
assert.deepEqual(nativeReplayedWasm, replayed);
console.log("Rust and TypeScript + Wasm reject the duplicate Todo at step 3.");
JS
