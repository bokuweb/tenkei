#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --bin tenkei
cli=$(realpath "${CARGO_TARGET_DIR:-target}/debug/tenkei")
root=$PWD
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir "$scratch/inputs"
rustc --edition 2024 --target x86_64-unknown-linux-musl -C linker=rust-lld -O examples/io/guest.rs -o "$scratch/guest"
node_modules/.bin/quint test examples/apps/inventory.qnt '--match=^orderTest$' --seed=1 --out-itf="$scratch/trace.json"
cd "$scratch"
node "$root/scripts/check-machine.mjs" "$cli" "$root/scripts/record-linux.sh"
