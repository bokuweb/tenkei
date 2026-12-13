import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { once } from "node:events";
import { appendFile, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { promisify } from "node:util";

const [cli, record] = process.argv.slice(2);
const run = (...args) => promisify(execFile)(cli, ["io", ...args], {timeout: 240000});
const { states } = JSON.parse(await readFile("trace.json", "utf8"));
const commands = states.map(({ command }) => {
  if (command.kind === "open") return "open";
  assert.equal(command.kind, "order");
  return command.id;
});
await writeFile("inputs/commands", commands.join("\n"));
const expected = states.map(({ observation }) => observation.remaining["#bigint"] + " " + observation.status);
const nonce = randomBytes(32);
let requests = "";
let connections = 0;
const server = createServer(socket => {
  connections++;
  socket.on("data", data => { requests += data; });
  socket.write(nonce);
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
try {
  await writeFile("inputs/server", "10.0.2.2:" + server.address().port);
  await writeFile("stock.raw", Buffer.alloc(2097152));
  await promisify(execFile)(record, ["bundle", "guest", "--disk", "stock.raw", "--network"], {
    env: { ...process.env, TENKEI_BIN: cli, TENKEI_INPUTS: "inputs" },
    timeout: 360000,
  });
  assert.equal(requests, ["order", ...expected, ""].join("\n"));
  assert.equal(connections, 1);
  const transcript = await readFile("bundle/console.bin", "utf8");
  const observations = transcript.split(/\r?\n/).filter(line => line.startsWith("order "));
  assert.deepEqual(observations, expected.map(line => "order " + line));
  assert.ok(transcript.includes(createHash("sha256").update(nonce).digest("hex")));
  assert.deepEqual(await readFile("stock.raw"), Buffer.alloc(2097152));
  await run("replay", "bundle");
  assert.equal(connections, 1, "replay must not reconnect");
} finally {
  server.close();
  server.closeAllConnections?.();
}
const legacy = JSON.parse(await readFile("bundle/manifest.json", "utf8"));
assert.equal(legacy.memory_mib, 256);
delete legacy.memory_mib;
await writeFile("bundle/manifest.json", JSON.stringify(legacy));
await run("replay", "bundle");
await assert.rejects(run("record", "bundle", "--kernel", "bundle/kernel", "--initrd", "bundle/initrd"));
await appendFile("bundle/events.bin", Buffer.from([0]));
await assert.rejects(run("replay", "bundle"), /recording digest mismatch/);
console.log("VM replay matched disk, clock, child and network observations, with no live server or duplicate requests.");
