#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --bin tenkei
cli=$(realpath "${CARGO_TARGET_DIR:-target}/debug/tenkei")
root=$PWD
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir "$scratch/overlay"
cp examples/io/init "$scratch/overlay/tenkei"
rustc --edition 2024 --target x86_64-unknown-linux-musl -C linker=rust-lld -O examples/io/guest.rs -o "$scratch/overlay/guest"
node_modules/.bin/quint test examples/apps/inventory.qnt '--match=^orderTest$' --seed=1 --out-itf="$scratch/trace.json"
cd "$scratch"
base=https://dl-cdn.alpinelinux.org/alpine/v3.22/releases/x86_64
for name in initramfs-virt vmlinuz-virt; do
  curl -fsSL --retry 3 "$base/netboot/$name" -o "$name"
done
cat >checksums <<'SUMS'
6dde230b0e49d80c54337e2854d7cff6e8c9aa8cfa37588eaf9df4dd325a87a9  initramfs-virt
8ce908a8cb28d55adcacacf8a16609fa400e07a8826f0084ae5b13b8cb91b9ab  vmlinuz-virt
SUMS
if ! sha256sum -c checksums; then
  curl -fsSL --retry 3 "$base/alpine-netboot-3.22.8-x86_64.tar.gz" -o netboot.tar.gz
  for name in initramfs-virt vmlinuz-virt; do
    tar -xOf netboot.tar.gz "boot/$name" > "$name"
  done
  sha256sum -c checksums
fi
node "$root/scripts/check-machine.mjs" "$cli"
