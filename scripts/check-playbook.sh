#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

fixture=fixtures/playbook-revoked-replay.itf.json
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

if [ "$#" -ne 0 ] && { [ "$1" != "--driver" ] || [ "$#" -lt 2 ]; }; then
  echo "usage: ./scripts/check-playbook.sh [--driver program [args...]]" >&2
  exit 2
fi

export PATH="$PWD/node_modules/.bin:$PATH"
./scripts/generate-playbook.sh "$scratch/regenerated.json"
cmp "$fixture" "$scratch/regenerated.json"
mkdir "$scratch/traces"
quint test specs/playbook.qnt --seed=1 --out-itf="$scratch/traces/{test}.json"

quint run specs/playbook.qnt --init=explore --invariant=consistent --seed=42 \
  --n-threads=1 --max-samples=40 --max-steps=20 --n-traces=4 --verbosity=1 \
  --out-itf="$scratch/traces/seq-{seq}.json"
for i in 0 1 2 3; do
  test -s "$scratch/traces/seq-$i.json"
done

node_modules/.bin/tsc --noEmit --strict --noUncheckedIndexedAccess --target ES2023 --module NodeNext --allowImportingTsExtensions --erasableSyntaxOnly --types node examples/playbook/replay.ts
cargo build --locked --release --example playbook
binary="${CARGO_TARGET_DIR:-target}/release/examples/playbook"
for trace in "$scratch"/traces/*.json; do
  printf '%s\n' "Checking ${trace##*/}"
  "$binary" replay "$trace"
  node examples/playbook/replay.ts "$trace" "$binary"
  node examples/playbook/replay.ts "$trace" "$binary" --driver python3 examples/sqlite_driver.py
  if [ "$#" -gt 0 ]; then
    node examples/playbook/replay.ts "$trace" "$binary" "$@"
  fi
done
node examples/playbook/cli.mjs "$binary" "$scratch/traces"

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
check_fault typescript node examples/playbook/replay.ts "$fixture" "$binary" --allow-revoked-replay
node --input-type=module - "$scratch/rust.json" "$scratch/typescript.json" <<'JS'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const [rust, typescript] = process.argv.slice(2).map((file) =>
  JSON.parse(readFileSync(file, "utf8")),
);
assert.deepEqual(rust, {
  law: "playbook.replay_requires_current_access",
  step: 3,
  path: "/code",
  expected: "FORBIDDEN",
  actual: "",
});
assert.deepEqual(typescript, rust);
console.log("Rust and TypeScript reject the same authorization fault at step 3.");
JS
