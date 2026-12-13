#!/bin/sh
set -eu
if [ "$#" -lt 2 ]; then
  echo 'usage: record-linux.sh NEW-DIR PROGRAM [--memory-mib N] [--network] [--disk RAW] [--timeout-ms N]' >&2
  exit 2
fi
root=$(cd "$(dirname "$0")/.." && pwd)
cli=${TENKEI_BIN:-"$root/target/debug/tenkei"}
out=$1
program=$2
shift 2
test -x "$cli" || { echo "Build tenkei or set TENKEI_BIN to its path" >&2; exit 2; }
test -f "$program" || { echo "Expected a guest program" >&2; exit 2; }
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir "$scratch/overlay"
cp "$root/examples/io/init" "$scratch/overlay/tenkei"
cp "$program" "$scratch/overlay/guest"
chmod 755 "$scratch/overlay/guest" "$scratch/overlay/tenkei"
if [ -n "${TENKEI_INPUTS:-}" ]; then
  test -d "$TENKEI_INPUTS"
  cp -R "$TENKEI_INPUTS" "$scratch/overlay/inputs"
fi
(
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
  cd overlay
  find . -print0 > ../paths
  cpio -0 -o -H newc < ../paths > ../overlay.cpio
  cat ../initramfs-virt ../overlay.cpio > ../initrd
)
"$cli" io record "$out" --kernel "$scratch/vmlinuz-virt" --initrd "$scratch/initrd" \
  --append "console=ttyS0 quiet nokaslr panic=1 rdinit=/tenkei" "$@"
