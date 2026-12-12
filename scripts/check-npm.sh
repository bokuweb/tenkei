#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

root=$PWD
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export PATH="$root/node_modules/.bin:$PATH"
npm pack --silent --pack-destination "$scratch"
cd "$scratch"
archive=$(realpath tenkei-*.tgz)
export npm_config_cache="$scratch/cache" npm_config_offline=true
mkdir launcher
cd launcher
printf '%s\n' '{"private":true}' > package.json
npm install --ignore-scripts --no-audit --no-fund "$archive"
node_modules/.bin/tenkei init "../new app"
cd "../new app"
npm install --ignore-scripts --no-audit --no-fund "$archive"
npm run replay
npm test
cat > client.mts <<'TS'
import { loadTenkei, replay, createCampaign, type Driver } from "tenkei";
import { loadTenkei as loadBrowser } from "tenkei/browser";
import { generateQuintTraces } from "tenkei/quint";
import { type History } from "tenkei/campaign";
import { recordNodeIO, replayNodeIO } from "tenkei/io/node";

const { tape } = await recordNodeIO(() => "recorded");
await replayNodeIO(tape, () => "replayed");

const bindings = await loadTenkei();
const drive: Driver = async command => command;
const history: History = { id: "sample", commands: [] };
createCampaign(bindings, () => [], () => () => ({ value: null, reached: [] }));
await replay(bindings, "sample", "{}", drive);
await loadBrowser(new URL("test.wasm", import.meta.url));
await generateQuintTraces({ spec: "stock.qnt", test: "reserveTest" });
TS
"$root/node_modules/.bin/tsc" --strict --noEmit --target ES2022 --module NodeNext client.mts
node --input-type=module <<'JS'
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync, unlinkSync } from "node:fs";
import { generateQuintTraces } from "tenkei/quint";
import { loadTenkei, traceVerdict } from "tenkei";
const bindings = await loadTenkei();
assert.deepEqual(traceVerdict(bindings, "stock", [1], [{checkpoint:"0",value:1}]), {kind:"pass"});
assert.equal(traceVerdict(bindings, "stock", [1], [{checkpoint:"0",value:undefined}]).kind, "violation");

const [generated] = await generateQuintTraces({spec: "stock.qnt", test: "reserveTest"});
assert.deepEqual(JSON.parse(generated).states, JSON.parse(readFileSync("stock.itf.json")).states);

const cli = (...args) => spawnSync("node_modules/.bin/tenkei", args, {encoding:"utf8"});
const driver = readFileSync("driver.js", "utf8");
writeFileSync("driver.js", driver.replace("remaining > 0", "remaining >= 0"));
assert.equal(cli("init", ".").status, 2);
assert.equal(cli("init", "--help").status, 2);
writeFileSync("external.js", `
import { readFile } from "node:fs/promises";
export default async (command, io) => {
  const source = await io.call("load", {file:"data.txt"}, () => readFile("data.txt", "utf8"));
  return JSON.parse(source)[command === "start" ? 0 : ++index];
};
let index = 0;`);
writeFileSync("data.txt", JSON.stringify([{remaining:1,accepted:true},{remaining:0,accepted:true},{remaining:0,accepted:false}]));
const capture = () => cli("capture", "stock.no_oversell", "stock.itf.json", "external.js", "recording.json");
assert.equal(cli("capture", "stock.no_oversell", "stock.itf.json", "missing.js", "recording.json").status, 2);
assert.equal(capture().status, 0);
assert.equal(capture().status, 2);
writeFileSync("data.txt","offline");
assert.equal(cli("offline", "recording.json", "external.js").status, 0);
writeFileSync("external.js", readFileSync("external.js", "utf8").replace('"load"', '"unexpected"'));
assert.equal(cli("offline", "recording.json", "external.js").status, 2);
writeFileSync("automatic.js", `
import { readFileSync } from "node:fs";
import { appendFile } from "node:fs/promises";
const rows = JSON.parse(readFileSync("input.json", "utf8"));
let cursor = 0;
export default async command => {
  await appendFile("audit.txt", command);
  return rows[cursor++];
};`);
writeFileSync("input.json", JSON.stringify([{remaining:1,accepted:true},{remaining:0,accepted:true},{remaining:0,accepted:false}]));
const automatic = cli("capture-node", "stock.no_oversell", "stock.itf.json", "automatic.js", "automatic.json");
assert.equal(automatic.status, 0, automatic.stderr);
const audit = readFileSync("audit.txt", "utf8");
unlinkSync("input.json");
const offline = () => cli("offline", "automatic.json", "automatic.js");
const restored = offline();
assert.equal(restored.status, 0, restored.stderr);
assert.equal(readFileSync("audit.txt", "utf8"), audit);
const program = readFileSync("automatic.js", "utf8");
writeFileSync("automatic.js", program.replace("rows[cursor++]", "{ ...rows[cursor++], accepted: true }"));
assert.equal(offline().status, 1);
writeFileSync("automatic.js", program.replace('appendFile("audit.txt", command)', 'appendFile("audit.txt", "changed")'));
assert.equal(offline().status, 2);
assert.equal(readFileSync("audit.txt", "utf8"), audit);
const result = cli("replay", "stock.no_oversell", "stock.itf.json", "driver.js");
assert.equal(result.status, 1, result.stderr);
assert.deepEqual(JSON.parse(result.stderr), {
  law:"stock.no_oversell", step:2, path:"/accepted", expected:false, actual:true
});
assert.equal(cli("check", "stock.no_oversell", "stock.qnt", "missingTest", "driver.js").status, 2);
writeFileSync("driver.js", driver);
JS
echo 'Installed and tested the npm tarball, stock project, driver fault and TypeScript declarations.'
if [ "${1:-}" = "--browser" ]; then
  node "$root/scripts/browser-npm.mjs" "$PWD"
fi
