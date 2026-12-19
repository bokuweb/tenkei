#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

root=$PWD
scratch=$(mktemp -d "${TMPDIR:-/tmp}/tenkei-npm.XXXXXXXX")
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
node "$root/scripts/check-skills.mjs"
node_modules/.bin/tenkei init "../new app"
cd "../new app"
npm install --ignore-scripts --no-audit --no-fund "$archive"
npm run replay
npm test
cat > client.mts <<'TS'
import { loadTenkei, replay, createCampaign, type Driver } from "tenkei";
import { loadTenkei as loadBrowser } from "tenkei/browser";
import { generateQuintTraces } from "tenkei/quint";
import { fastCheckCampaign } from "tenkei/oracles/core";
const stream = fastCheckCampaign(({ numRuns }) => Array.from({ length: numRuns }, () => true));
import { arbitrary, type Arbitrary, type OracleLaw } from "tenkei/oracles";
const flag: Arbitrary<boolean> = arbitrary.boolean();
const law: OracleLaw = { statement: "Accept once", authority: "stock.qnt", limits: "one item" };
import { type History } from "tenkei/campaign";
import { recordNodeIO, replayNodeIO, type NodeIOOptions } from "tenkei/io/node";

const options: NodeIOOptions = { workerMemory: "messages" };
const { tape } = await recordNodeIO(() => "recorded", options);
await replayNodeIO(tape, () => "replayed", options);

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
import { execFile, spawnSync } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:http";
import { promisify } from "node:util";
import { mkdirSync, readFileSync, rmSync, writeFileSync, unlinkSync } from "node:fs";
import { generateQuintTraces } from "tenkei/quint";
import { loadTenkei, traceVerdict } from "tenkei";
const core = await import("tenkei/oracles/core");
const full = await import("tenkei/oracles");
assert.equal(core.oracleProperty, full.oracleProperty);
assert.equal(await core.waitForIdle(() => true, 1), 1);
const drained = await core.settleQueue(() => true, 2, [Promise.reject("input")]);
assert.deepEqual(drained.producers, [{ status: "rejected", reason: "input" }]);
await assert.rejects(core.settleQueue(() => true, 2, [Promise.reject("input"), new Promise(() => {})]), error => {
  assert.ok(error instanceof core.OracleQueueTimeoutError);
  assert.deepEqual(error.producers, [{ status: "rejected", reason: "input" }, { status: "pending" }]);
  return true;
});
assert.equal(await core.waitForIdle(() => true, 2, { producers: [Promise.resolve()] }), 2);
assert.equal(core.differs("v", "same", 1, 2).kind, "violation");
assert.deepEqual(Object.keys(await import("tenkei/io/node")), ["recordNodeIO", "replayNodeIO"]);
const bindings = await loadTenkei();
assert.deepEqual(traceVerdict(bindings, "stock", [1], [{checkpoint:"0",value:1}]), {kind:"pass"});
assert.equal(traceVerdict(bindings, "stock", [1], [{checkpoint:"0",value:undefined}]).kind, "violation");

const [generated] = await generateQuintTraces({spec: "stock.qnt", test: "reserveTest"});
assert.deepEqual(JSON.parse(generated).states, JSON.parse(readFileSync("stock.itf.json")).states);

const cli = (...args) => spawnSync("node_modules/.bin/tenkei", args, {encoding:"utf8"});
const unit = { tag: "UNIT" };
writeFileSync("violation.json", JSON.stringify({
  status: "violated",
  counterexample: {
    "#meta": { format: "ITF" },
    states: [{ command: { first: unit, second: unit }, observation: unit }],
  },
}));
writeFileSync("units.js", `
export default command => Array.isArray(command.first) && Array.isArray(command.second)
  ? { tag: "UNIT" } : null;
`);
const violation = ["stock.units", "violation.json", "units.js"];
assert.equal(cli("replay-counterexample", "--unit-path", "/command/first", ...violation).status, 1);
const matched = cli("replay-counterexample", "--unit-path", "/command/first", "--unit-path", "/command/second", ...violation);
assert.equal(matched.status, 0, matched.stderr);
assert.match(matched.stdout, /invariant remains violated/);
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
writeFileSync("stock.js", driver);
for (const kind of ["abort", "timer", "read", "worker"]) {
  const file = kind + "-callback.json";
  writeFileSync("callback.js", `
import stock from "./stock.js";
import { Worker } from "node:worker_threads";
import { readFile } from "node:fs";
import { appendFile } from "node:fs/promises";
export default command => {
  if (command === "start") {
    const audit = async () => {
      await appendFile("rollback.log", "cancelled");
      throw Error("rollback failed");
    };
    if ("${kind}" === "read") readFile("order.txt", "utf8", (error, body) => {
      if (error || body !== "paid") throw Error("order missing");
      return audit();
    });
    else if ("${kind}" === "worker") new Worker("./order.cjs").once("message", message => {
      if (message !== "paid") throw Error("order missing");
      return audit();
    });
    else if ("${kind}" === "timer") setTimeout(audit, 10);
    else {
      const controller = new AbortController();
      controller.signal.onabort = audit;
      controller.abort();
    }
  }
  return stock(command);
};`);
  if (kind === "read") writeFileSync("order.txt", "paid");
  if (kind === "worker") writeFileSync("order.cjs", 'require("node:worker_threads").parentPort.postMessage("paid")');
  const callback = cli("capture-node", "stock.no_oversell", "stock.itf.json", "callback.js", file);
  assert.equal(callback.status, 2);
  assert.equal(callback.stderr.trim(), "rollback failed");
  assert.equal(JSON.parse(readFileSync(file, "utf8")).failure.exception.step, "callback");
  assert.equal(readFileSync("rollback.log", "utf8"), "cancelled");
  unlinkSync("rollback.log");
  if (kind === "read") unlinkSync("order.txt");
  if (kind === "worker") unlinkSync("order.cjs");
  const callbackReplay = cli("offline", file, "callback.js");
  assert.equal(callbackReplay.status, 2);
  assert.equal(callbackReplay.stderr, callback.stderr);
  assert.throws(() => readFileSync("rollback.log"), { code: "ENOENT" });
  console.log(`Replayed a rejected ${kind} callback without repeating the audit write.`);
}

const delayedDriver = `
import { appendFile } from "node:fs/promises";
import { setTimeout as delay } from "node:timers/promises";
export default () => {
  void delay(25, "rejected", { ref: false }).then(value => appendFile("audit.log", value)).catch(() => {});
  throw Error("reservation failed");
};`;
writeFileSync("delayed.js", delayedDriver);
const delayed = cli("capture-node", "stock.no_oversell", "stock.itf.json", "delayed.js", "delayed.json");
assert.equal(delayed.status, 2);
assert.equal(delayed.stderr.trim(), "reservation failed");
assert.equal(readFileSync("audit.log", "utf8"), "rejected");
assert.equal(JSON.parse(readFileSync("delayed.json", "utf8")).tape.calls.length, 1);
unlinkSync("audit.log");
const delayedReplay = cli("offline", "delayed.json", "delayed.js");
assert.equal(delayedReplay.status, 2);
assert.equal(delayedReplay.stderr, delayed.stderr);
writeFileSync("delayed.js", delayedDriver.replace('"rejected"', '"changed"'));
const changedReplay = cli("offline", "delayed.json", "delayed.js");
assert.equal(changedReplay.status, 2);
assert.match(changedReplay.stderr, /I\/O input changed at index 0/);
assert.throws(() => readFileSync("audit.log"), { code: "ENOENT" });
console.log("Replayed a delayed reservation audit without writing the file and detected a changed payload.");
const abortDriver = `
import { appendFile } from "node:fs/promises";
export default () => {
  const signal = AbortSignal.timeout(30);
  signal.onabort = () => void appendFile("expired.log", signal.reason.name).catch(() => {});
  throw Error("reservation failed");
};`;
writeFileSync("aborted.js", abortDriver);
const abortCapture = cli("capture-node", "stock.no_oversell", "stock.itf.json", "aborted.js", "aborted.json");
assert.equal(abortCapture.status, 2);
assert.equal(abortCapture.stderr.trim(), "reservation failed");
assert.equal(readFileSync("expired.log", "utf8"), "TimeoutError");
assert.equal(JSON.parse(readFileSync("aborted.json", "utf8")).tape.calls.length, 1);
unlinkSync("expired.log");
const abortReplay = cli("offline", "aborted.json", "aborted.js");
assert.equal(abortReplay.status, 2);
assert.equal(abortReplay.stderr, abortCapture.stderr);
writeFileSync("aborted.js", abortDriver.replace("signal.reason.name", '"changed"'));
assert.match(cli("offline", "aborted.json", "aborted.js").stderr, /I\/O input changed at index 0/);
assert.throws(() => readFileSync("expired.log"), { code: "ENOENT" });
console.log("Replayed the timeout signal after a driver exception and detected a changed audit without writing it.");
const sharedDriver = `
import { once } from "node:events";
import { MessageChannel, Worker } from "node:worker_threads";
const state = new Int32Array(new SharedArrayBuffer(4, { maxByteLength: 8 }));
const { port1, port2 } = new MessageChannel();
let exit;
export default async command => {
  if (command === "start") {
    state[0] = 1;
    const worker = new Worker("./shared-worker.cjs", { workerData: { state, port2 }, transferList: [port2] });
    exit = Promise.all([once(worker, "exit"), once(port1, "close")]);
  }
  port1.postMessage(command);
  const [done] = await once(port1, "message");
  if (done) {
    port1.ref();
    await exit;
  }
  return { remaining: Atomics.load(state, 0), accepted: Atomics.load(state, 1) === 1 };
};`;
writeFileSync("shared-driver.js", sharedDriver);
writeFileSync("shared-worker.cjs", `
const { workerData: { state, port2 } } = require("node:worker_threads");
port2.on("message", command => {
  if (command === "start") state.buffer.grow(8);
  const accepted = command === "start" || Atomics.compareExchange(state, 0, 1, 0) === 1;
  Atomics.store(state, 1, Number(accepted));
  port2.postMessage(!accepted);
  if (!accepted) port2.close();
});`);
const shared = cli("capture-node", "--worker-memory", "stock.no_oversell", "stock.itf.json", "shared-driver.js", "shared.json");
assert.equal(shared.status, 0, shared.stderr);
unlinkSync("shared-worker.cjs");
const offlineShared = () => cli("offline", "--worker-memory", "shared.json", "shared-driver.js");
const replayedShared = offlineShared();
assert.equal(replayedShared.status, 0, replayedShared.stderr);
assert.equal(cli("offline", "shared.json", "shared-driver.js").status, 2);
writeFileSync("shared-driver.js", sharedDriver.replace("state[0] = 1", "state[0] = 2"));
const changedShared = offlineShared();
assert.equal(changedShared.status, 2);
assert.match(changedShared.stderr, /I\/O input changed/);
writeFileSync("shared-driver.js", sharedDriver.replace("maxByteLength: 8", "maxByteLength: 12"));
const changedLimit = offlineShared();
assert.equal(changedLimit.status, 2);
assert.match(changedLimit.stderr, /I\/O input changed/);
console.log("Replayed growing stock counters through a transferred port without the Worker file and detected changes to the initial quantity and capacity.");
mkdirSync("inventory");
mkdirSync("inventory/archived");
writeFileSync("inventory/archived/old.txt", "sold");
writeFileSync("inventory/unit.txt", "available");
writeFileSync("directory.js", `
import { glob, opendir } from "node:fs/promises";
import { watch } from "node:fs";
import { once } from "node:events";
let remaining;
export default async command => {
  if (command === "start") {
    const watcher = watch("inventory", { encoding: "utf8" });
    try {
      await once(watcher, "change", { signal: AbortSignal.timeout(5000) });
    } finally {
      watcher.close();
    }
    const available = new Set();
    for await (const name of glob("**/*.txt", { cwd: "inventory", exclude: name => name === "archived" })) available.add(name);
    remaining = 0;
    for await (const entry of await opendir("inventory")) {
      if (entry.isFile() && available.has(entry.name)) remaining++;
    }
    return { remaining, accepted: true };
  }
  const accepted = remaining > 0;
  if (accepted) remaining--;
  return { remaining, accepted };
};`);
const updates = setInterval(() => writeFileSync("inventory/pulse", String(Date.now())), 40);
try {
  await promisify(execFile)("node_modules/.bin/tenkei", [
    "capture-node", "stock.no_oversell", "stock.itf.json", "directory.js", "scan.json",
  ], { timeout: 15000 });
} finally {
  clearInterval(updates);
}
rmSync("inventory", { recursive: true });
const replayScan = cli("offline", "scan.json", "directory.js");
assert.equal(replayScan.status, 0, replayScan.stderr);
const directory = readFileSync("directory.js", "utf8");
writeFileSync("directory.js", directory.replace('watch("inventory"', 'watch("other"'));
const changedWatcher = cli("offline", "scan.json", "directory.js");
assert.equal(changedWatcher.status, 2);
assert.match(changedWatcher.stderr, /I\/O input changed/);
assert.throws(() => readFileSync("inventory/unit.txt"), { code: "ENOENT" });
console.log("Replayed a file notification offline and detected a different watch path.");
writeFileSync("directory.js", directory.replace("archived", "active"));
const changedFilter = cli("offline", "scan.json", "directory.js");
assert.equal(changedFilter.status, 2);
assert.match(changedFilter.stderr, /I\/O input changed/);
writeFileSync("directory.js", directory.replace("*.txt", "*.csv"));
const drift = cli("offline", "scan.json", "directory.js");
assert.equal(drift.status, 2);
assert.match(drift.stderr, /I\/O input changed/);
console.log("Replayed a deleted inventory directory and detected changes to both the glob and its predicate.");
mkdirSync("incoming");
writeFileSync("incoming/unit", "available");
writeFileSync("incoming/old", "sold");
writeFileSync("copy.js", `
import { cp, mkdtempDisposable, readFile, readdir, stat } from "node:fs/promises";
let remaining;
export default async command => {
  if (command === "start") {
    await using stage = await mkdtempDisposable("stage-");
    await cp("incoming", stage.path, {
      recursive: true,
      async filter(source) {
        if ((await stat(source)).isDirectory()) return true;
        return await readFile(source, "utf8") === "available";
      },
    });
    remaining = (await readdir(stage.path)).length;
    return { remaining, accepted: true };
  }
  const accepted = remaining > 0;
  if (accepted) remaining--;
  return { remaining, accepted };
};`);
const captureCopy = cli("capture-node", "stock.no_oversell", "stock.itf.json", "copy.js", "copy.json");
assert.equal(captureCopy.status, 0, captureCopy.stderr);
rmSync("incoming", { recursive: true });
const replayCopy = cli("offline", "copy.json", "copy.js");
assert.equal(replayCopy.status, 0, replayCopy.stderr);
writeFileSync("copy.js", readFileSync("copy.js", "utf8").replace('"available"', '"sold"'));
const changedCopy = cli("offline", "copy.json", "copy.js");
assert.equal(changedCopy.status, 2);
assert.match(changedCopy.stderr, /I\/O input changed/);
console.log("Replayed a filtered copy into a disposable directory and detected a changed selection.");
const commands = JSON.parse(generated).states.map(state => state.command);
mkdirSync("uploads");
const names = commands.map((command, index) => {
  const name = "uploads/" + index;
  writeFileSync(name, command);
  return name;
});
writeFileSync("uploads/list", names.join("\r\n"));
writeFileSync("automatic.cjs", `
const { readFileSync } = require("node:fs");
const { appendFile, open } = require("node:fs/promises");
const run = require("node:util").promisify(require("node:child_process").execFile);
const { Worker } = require("node:worker_threads");
const { once } = require("node:events");
const base = readFileSync("origin", "utf8");
let cursor = 0;
const uploads = [];
module.exports = async command => {
  if (!cursor) {
    const list = await open("uploads/list");
    for await (const path of list.readLines({ highWaterMark: 2 })) uploads.push(path);
  }
  const file = await open(uploads[cursor]);
  const body = file.readableWebStream({ autoClose: true });
  const response = await fetch(base + "/" + cursor++, { method: "POST", body, duplex: "half" });
  await appendFile("audit.txt", command);
  const { stdout } = await run(process.execPath, ["worker.cjs", await response.text()]);
  const worker = new Worker("./thread.cjs", { workerData: stdout });
  const [reply] = await once(worker, "message");
  await once(worker, "exit");
  return JSON.parse(reply);
};`);
writeFileSync("thread.cjs", `
const { parentPort, workerData } = require("node:worker_threads");
require("node:fs").appendFileSync("audit.txt", "thread");
parentPort.postMessage(workerData);`);
writeFileSync("worker.cjs", `
require("node:fs").appendFileSync("audit.txt", "child");
process.stdout.write(process.argv[2]);`);
const requests = [];
const server = createServer(async (request, response) => {
  let command = "";
  for await (const data of request) command += data;
  requests.push(command);
  const index = Number(request.url.slice(1));
  response.end(JSON.stringify({ remaining: index === 0 ? 1 : 0, accepted: index < 2 }));
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
try {
  writeFileSync("origin", "http://127.0.0.1:" + server.address().port);
  await promisify(execFile)("node_modules/.bin/tenkei", [
    "capture-node", "stock.no_oversell", "stock.itf.json", "automatic.cjs", "automatic.json",
  ], { timeout: 30000 });
} finally {
  server.close();
  server.closeAllConnections();
  await once(server, "close");
}
assert.deepEqual(requests, commands);
rmSync("uploads", { recursive: true });
const audit = readFileSync("audit.txt", "utf8");
assert.equal(audit, requests.map(command => command + "childthread").join(""));
unlinkSync("origin");
unlinkSync("worker.cjs");
unlinkSync("thread.cjs");
const offline = () => cli("offline", "automatic.json", "automatic.cjs");
const restored = offline();
assert.equal(restored.status, 0, restored.stderr);
assert.equal(readFileSync("audit.txt", "utf8"), audit);
const program = readFileSync("automatic.cjs", "utf8");
writeFileSync("automatic.cjs", program.replace("highWaterMark: 2", "highWaterMark: 5"));
const changedRead = offline();
assert.equal(changedRead.status, 2);
assert.match(changedRead.stderr, /I\/O input changed/);
console.log("Replayed file uploads offline after deleting the line index and payloads and stopping the server.");
writeFileSync("automatic.cjs", program.replace("JSON.parse(reply)", "{ ...JSON.parse(reply), accepted: true }"));
assert.equal(offline().status, 1);
writeFileSync("automatic.cjs", program.replace('appendFile("audit.txt", command)', 'appendFile("audit.txt", "changed")'));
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
