#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

export PATH="$PWD/node_modules/.bin:$PATH"
if [ "$(quint --version)" != "0.33.1" ]; then
  printf '%s\n' 'Install Quint 0.33.1 to regenerate the fixture.' >&2
  exit 2
fi

temp_dir=$(mktemp -d)
trap 'rm -rf "$temp_dir"' EXIT
quint test specs/playbook.qnt --match='^revokedReplayTest$' --seed=1 --out-itf="$temp_dir/raw.itf.json"

node --input-type=module - "$temp_dir/raw.itf.json" "${1:-fixtures/playbook-revoked-replay.itf.json}" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";

const trace = JSON.parse(readFileSync(process.argv[2], "utf8"));
delete trace["#meta"].description;
delete trace["#meta"].timestamp;
writeFileSync(process.argv[3], JSON.stringify(trace, null, 2) + "\n");
JS
