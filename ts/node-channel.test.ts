import assert from "node:assert/strict";
import { exec, execFile, fork, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import net from "node:net";
import dgram from "node:dgram";
import dns from "node:dns";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { type TestContext } from "node:test";
import { promisify } from "node:util";
import { recordNodeIO, replayNodeIO } from "./node-io.ts";

async function fixture(t: TestContext, source: string) {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-child-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, "worker.cjs");
  const log = join(dir, "log");
  await writeFile(file, `require("fs").appendFileSync(${JSON.stringify(log)}, "ran");\n${source}`);
  return { file, log };
}

test("spawn reproduces interactive stdio, process metadata and a nonzero exit without a worker", async t => {
  const { file, log } = await fixture(t, `
    process.stdout.write("ready");
    process.stdin.on("data", chunk => process.stdout.write(chunk));
    process.stdin.on("end", () => {
      process.stderr.write("done");
      process.exitCode = 7;
    });
  `);
  const driver = async (byte = 255) => {
    const worker = spawn(process.execPath, [file]);
    const events: unknown[] = [];
    worker.on("spawn", () => events.push(["spawn", worker.pid]));
    worker.stderr.on("data", data => events.push(["stderr", data.toString()]));
    worker.stdout.on("data", data => events.push(["stdout", data]));
    worker.on("exit", (code, signal) => events.push(["exit", code, signal]));
    const [ready] = await once(worker.stdout, "data");
    assert.equal(ready.toString(), "ready");
    worker.stdin.end(Buffer.from([0, byte, 128]));
    const result = await once(worker, "close");
    return { events, result, exit: worker.exitCode };
  };
  const { value, tape } = await recordNodeIO(() => driver());
  assert.deepEqual(value.result, [7, null]);
  assert.equal(value.exit, 7);
  assert.deepEqual(value.events.filter(e => Array.isArray(e) && e[0] === "stdout"), [
    ["stdout", Buffer.from("ready")], ["stdout", Buffer.from([0, 255, 128])],
  ]);
  await rm(file);
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver(90)), { kind: "drift" });
  assert.equal(await readFile(log, "utf8"), "ran");
});

test("execFile and exec preserve callbacks, promisified output, launch errors and exit status", async t => {
  const { file, log } = await fixture(t, `
    process.stdout.write("answer");
    process.stderr.write("problem");
    process.exitCode = Number(process.argv[2]);
  `);
  const driver = async () => {
    const run = promisify(execFile);
    const ok = run(process.execPath, [file, "0"]);
    assert.ok(ok.child.pid);
    const output = await ok;
    assert.deepEqual(output, { stdout: "answer", stderr: "problem" });
    await assert.rejects(run(process.execPath, [file, "3"]), { code: 3, stdout: "answer", stderr: "problem" });
    await assert.rejects(run(file + ".missing"), { code: "ENOENT" });
    const text = await new Promise((resolve, reject) =>
      exec("printf 'shell'", (error, result) => error ? reject(error) : resolve(result)));
    return [output, text];
  };
  const { value, tape } = await recordNodeIO(driver);
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, driver), value);
  assert.equal(await readFile(log, "utf8"), "ranran");
});

test("fork replays a two-way IPC exchange and disconnect", async t => {
  const { file, log } = await fixture(t, `
    process.on("message", data => {
      process.send({ next: data.id + 1 });
      process.disconnect();
    });
  `);
  const driver = async () => {
    const child = fork(file, [], { silent: true, execArgv: [] });
    const closed = once(child, "close");
    const reply = once(child, "message");
    await new Promise<void>((resolve, reject) =>
      child.send({ id: 41 }, error => error ? reject(error) : resolve()));
    const [message] = await reply;
    const [code] = await closed;
    return [message, code, child.connected];
  };
  const { value, tape } = await recordNodeIO(driver);
  assert.deepEqual(value, [{ next: 42 }, 0, false]);
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, driver), value);
  assert.equal(await readFile(log, "utf8"), "ran");
});

test("concurrent TCP clients preserve replies and endpoint metadata after shutdown", { timeout: 10000 }, async () => {
  const received: Buffer[] = [];
  let connections = 0;
  const server = net.createServer(socket => {
    connections++;
    socket.on("data", data => {
      received.push(Buffer.from(data));
      socket.end(Buffer.from([data[0], 255, 0]));
    });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const client = async (id: number) => {
    const socket = id === 1 ? net.connect(address.port, address.address)
      : new net.Socket().connect({ host: address.address, port: address.port });
    const result: Buffer[] = [];
    socket.on("data", chunk => result.push(chunk));
    const closed = once(socket, "close");
    await once(socket, "connect");
    const remote = [socket.remoteAddress, socket.remotePort];
    socket.write(Buffer.from([id]));
    const [error] = await closed;
    return { remote, result, error, bytes: [socket.bytesWritten, socket.bytesRead] };
  };
  const driver = () => Promise.all([client(1), client(2)]);
  const { value, tape } = await recordNodeIO(driver).finally(() => server.close());
  assert.equal(connections, 2);
  assert.deepEqual(received.map(bytes => bytes[0]).sort(), [1, 2]);
  assert.deepEqual(value, [1, 2].map(id => ({
    remote: [address.address, address.port], result: [Buffer.from([id, 255, 0])], error: false, bytes: [1, 3],
  })));
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), driver), value);
  assert.equal(connections, 2);
});

test("TCP write drift fails without sending the changed bytes to the live server", { timeout: 10000 }, async () => {
  let connections = 0;
  const server = net.createServer(socket => {
    connections++;
    socket.once("data", () => socket.end("ok"));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const request = async (body: string) => {
    const socket = net.createConnection(address.port, address.address);
    const closed = once(socket, "close");
    socket.resume();
    socket.end(body);
    return closed;
  };
  try {
    const { value, tape } = await recordNodeIO(() => request("one"));
    assert.deepEqual(await replayNodeIO(tape, () => request("one")), value);
    await assert.rejects(replayNodeIO(tape, () => request("two")), { kind: "drift" });
    assert.equal(connections, 1);
  } finally {
    server.close();
  }
});

test("refused TCP connection replays the original error even when the port is later live", { timeout: 10000 }, async () => {
  const server = net.createServer(socket => socket.end());
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  server.close();
  await once(server, "close");
  const driver = async () => {
    const socket = net.connect(address.port, address.address);
    const [failure] = await once(socket, "error");
    return { code: failure.code, address: failure.address, port: failure.port };
  };
  const { value, tape } = await recordNodeIO(driver);
  assert.deepEqual(value, { code: "ECONNREFUSED", address: address.address, port: address.port });
  server.listen(address.port, address.address);
  await once(server, "listening");
  try {
    assert.deepEqual(await replayNodeIO(tape, driver), value);
  } finally {
    server.close();
  }
});

test("UDP replays binary datagrams and send acknowledgements with no live receiver", { timeout: 10000 }, async () => {
  let requests = 0;
  const server = dgram.createSocket("udp4");
  server.on("message", (bytes, from) => {
    requests++;
    server.send(bytes, from.port, from.address);
  });
  server.bind(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  const driver = async () => {
    const client = dgram.createSocket("udp4");
    client.connect(address.port, address.address);
    await once(client, "connect");
    const remote = client.remoteAddress();
    const reply = once(client, "message");
    const count = await new Promise<number>((resolve, reject) => {
      client.send(Buffer.from([255, 0, 73]), (error, bytes) => error ? reject(error) : resolve(bytes));
    });
    const [data, sender] = await reply;
    client.close();
    await once(client, "close");
    return [remote, data, sender.port, count];
  };
  const { value, tape } = await recordNodeIO(driver).finally(() => server.close());
  assert.deepEqual(value, [address, Buffer.from([255, 0, 73]), address.port, 3]);
  assert.deepEqual(await replayNodeIO(tape, driver), value);
  assert.equal(requests, 1);
});

test("inbound TCP replay accepts recorded requests while another server owns the port", { timeout: 10000 }, async () => {
  let port = 0;
  let notify!: (port: number) => void;
  const ready = new Promise<number>(resolve => {
    notify = resolve;
  });
  function driver() {
    return new Promise<string>((resolve, reject) => {
      const server = net.createServer(socket => {
        socket.once("data", bytes => {
          socket.end("reply");
          server.close(() => resolve(bytes.toString()));
        });
      });
      server.on("error", reject);
      server.listen(0, "127.0.0.1", () => {
        const address = server.address();
        assert.ok(address && typeof address !== "string");
        port = address.port;
        notify(port);
      });
    });
  }
  const recorded = recordNodeIO(driver);
  const client = net.connect(await ready, "127.0.0.1");
  client.write("hello");
  const [response] = await once(client, "data");
  assert.equal(response.toString(), "reply");
  const { value, tape } = await recorded;
  assert.equal(value, "hello");
  const occupied = net.createServer(socket => socket.destroy());
  occupied.listen(port, "127.0.0.1");
  await once(occupied, "listening");
  try {
    assert.equal(await replayNodeIO(tape, driver), value);
  } finally {
    occupied.close();
  }
});

test("a driver can replay both ends of one TCP exchange", { timeout: 10000 }, async () => {
  async function driver() {
    const server = net.createServer(peer => peer.once("data", data => peer.end(data)));
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    const client = net.connect(address.port, address.address);
    client.end("request");
    const [response] = await once(client, "data");
    server.close();
    await once(server, "close");
    return response.toString();
  }
  const { value, tape } = await recordNodeIO(driver);
  assert.equal(value, "request");
  assert.equal(await replayNodeIO(JSON.parse(JSON.stringify(tape)), driver), value);
});

test("DNS lookup replays the address and family and rejects a changed hostname", async () => {
  const driver = async (name = "localhost") => {
    const results = await new Promise<[string, number]>((resolve, reject) =>
      dns.lookup(name, 4, (error, address, family) => error ? reject(error) : resolve([address, family])));
    return [results, await dns.promises.lookup(name, 4), await promisify(dns.lookup)(name, 4)];
  };
  const { tape, value } = await recordNodeIO(() => driver());
  assert.equal(tape.calls.length, 3);
  assert.deepEqual(value[0], ["127.0.0.1", 4]);
  assert.deepEqual(value[1], { address: "127.0.0.1", family: 4 });
  assert.deepEqual(value[2], value[1]);
  assert.deepEqual(await replayNodeIO(tape, () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver("different.invalid")), { kind: "drift" });
});

test("custom resolvers replay local DNS answers after the nameserver stops", { timeout: 10000 }, async () => {
  const server = dgram.createSocket("udp4");
  server.on("message", (query, sender) => {
    const reply = Buffer.concat([query, Buffer.from("c00c000100010000003c0004c0000201", "hex")]);
    reply.writeUInt16BE(0x8180, 2);
    reply.writeUInt16BE(1, 6);
    server.send(reply, sender.port, sender.address);
  });
  server.bind(0, "127.0.0.1");
  await once(server, "listening");
  const servers = [`127.0.0.1:${server.address().port}`];
  async function driver() {
    const callbacks = new dns.Resolver();
    const promises = new dns.promises.Resolver();
    callbacks.setServers(servers);
    promises.setServers(servers);
    const viaCallback = new Promise<string[]>((resolve, reject) =>
      callbacks.resolve4("app.test", (error, data) => error ? reject(error) : resolve(data)));
    return Promise.all([viaCallback, promises.resolve4("app.test")]);
  }
  const { value, tape } = await recordNodeIO(driver).finally(() => server.close());
  assert.deepEqual(value, [["192.0.2.1"], ["192.0.2.1"]]);
  assert.deepEqual(await replayNodeIO(tape, driver), value);
});
