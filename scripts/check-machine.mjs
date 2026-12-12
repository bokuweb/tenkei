import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { once } from "node:events";
import { appendFile, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { promisify } from "node:util";

const [cli] = process.argv.slice(2);
const run = (...args) => promisify(execFile)(cli, ["io", ...args], {timeout: 240000});
const { states } = JSON.parse(await readFile("trace.json", "utf8"));
const commands = states.map(({ command }) => {
  if (command.kind === "open") return "open";
  assert.equal(command.kind, "order");
  return command.id;
});
await writeFile("overlay/commands", commands.join("\n"));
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
  await writeFile("overlay/server", "10.0.2.2:" + server.address().port);
  await promisify(execFile)("sh", ["-ec", "cd overlay; printf '%s\\n' tenkei guest server commands | cpio -o -H newc >../overlay.cpio"]);
  await writeFile("initrd", Buffer.concat([await readFile("initramfs-virt"), await readFile("overlay.cpio")]));
  await writeFile("stock.raw", Buffer.alloc(2097152));
  await run("record", "bundle", "--kernel", "vmlinuz-virt", "--initrd", "initrd",
    "--disk", "stock.raw", "--network", "--append", "console=ttyS0 quiet nokaslr panic=1 rdinit=/tenkei");
  assert.equal(requests, ["order", ...expected, ""].join("\n"));
  assert.equal(connections, 1);
  const transcript = await readFile("bundle/console.bin", "utf8");
  assert.ok(transcript.includes(createHash("sha256").update(nonce).digest("hex")));
  assert.deepEqual(await readFile("stock.raw"), Buffer.alloc(2097152));
  await run("replay", "bundle");
  assert.equal(connections, 1, "replay must not reconnect");
} finally {
  server.close();
  server.closeAllConnections?.();
}
await run("replay", "bundle");
await assert.rejects(run("record", "bundle", "--kernel", "vmlinuz-virt", "--initrd", "initrd"));
await appendFile("bundle/events.bin", Buffer.from([0]));
await assert.rejects(run("replay", "bundle"), /recording digest mismatch/);
console.log("VM replay matched disk, clock, child and network observations, with no live server or duplicate requests.");
