#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

./scripts/build-wasm.sh target/tenkei-wasm
rm -rf npm/dist
node_modules/.bin/tsc -p npm/tsconfig.json
mkdir -p npm/dist/target/tenkei-wasm
cp target/tenkei-wasm/tenkei.js target/tenkei-wasm/tenkei_bg.wasm npm/dist/target/tenkei-wasm/
{
  printf '%s\n' '/// <reference lib="esnext.disposable" />'
  cat target/tenkei-wasm/tenkei.d.ts
} > npm/dist/target/tenkei-wasm/tenkei.d.ts
