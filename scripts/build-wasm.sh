#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

if [ "$(wasm-bindgen --version)" != "wasm-bindgen 0.2.128" ]; then
  printf '%s\n' 'Install wasm-bindgen-cli 0.2.128 to build Tenkei for WebAssembly.' >&2
  exit 2
fi

target_dir=${CARGO_TARGET_DIR:-target}
out_dir=${1:-"$target_dir/tenkei-wasm"}
cargo build --locked --lib --features wasm --target wasm32-unknown-unknown --release --target-dir "$target_dir"
wasm-bindgen --target web --out-dir "$out_dir" "$target_dir/wasm32-unknown-unknown/release/tenkei.wasm"
printf '%s\n' '{"type":"module","private":true}' > "$out_dir/package.json"
