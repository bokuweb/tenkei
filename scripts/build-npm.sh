#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

./scripts/build-wasm.sh target/tenkei-wasm
rm -rf npm/dist
node_modules/.bin/tsc -p npm/tsconfig.json
node_modules/.bin/tsc npm/route.ts --target ES2022 --module commonjs --skipLibCheck --outDir npm/dist/cjs
mv npm/dist/cjs/route.js npm/dist/npm/route.cjs
rmdir npm/dist/cjs
mkdir -p npm/dist/target/tenkei-wasm
cp target/tenkei-wasm/tenkei.js target/tenkei-wasm/tenkei_bg.wasm npm/dist/target/tenkei-wasm/
{
  printf '%s\n' '/// <reference lib="esnext.disposable" />'
  cat target/tenkei-wasm/tenkei.d.ts
} > npm/dist/target/tenkei-wasm/tenkei.d.ts
