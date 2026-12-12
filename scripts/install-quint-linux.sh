#!/bin/sh
set -eu
[ "$(uname -sm)" = "Linux x86_64" ]
dir="${QUINT_HOME:-$HOME/.quint}/rust-evaluator-v0.7.1"
archive=$(mktemp)
trap 'rm -f "$archive"' EXIT
curl -fsSL --retry 3 https://github.com/quint-co/quint/releases/download/evaluator/v0.7.1/quint_evaluator-x86_64-unknown-linux-gnu.tar.gz -o "$archive"
echo "ce0502bdef65dc26c242a9e56379a9bb26de6f3db38f0e3989339d46a542f5eb  $archive" | sha256sum --check
mkdir -p "$dir"
tar -xzf "$archive" -C "$dir" quint_evaluator
chmod +x "$dir/quint_evaluator"
