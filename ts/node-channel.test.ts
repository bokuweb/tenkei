import assert from "node:assert/strict";
import { exec, execFile, execFileSync, fork, spawn } from "node:child_process";
import { errorMonitor, once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import net from "node:net";
import tls from "node:tls";
import http from "node:http";
import https from "node:https";
import dgram from "node:dgram";
import dns from "node:dns";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { type TestContext } from "node:test";
import { promisify } from "node:util";
import { MessageChannel, Worker } from "node:worker_threads";
import type { IOContext } from "./io.ts";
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

function listen(server: net.Server, notify: (port: number) => void) {
  server.listen(0, "127.0.0.1", () => {
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    notify(address.port);
  });
}

async function certificate(t: TestContext) {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-tls-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cert = join(dir, "cert.pem");
  const key = join(dir, "key.pem");
  execFileSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
    "-subj", "/CN=localhost", "-keyout", key, "-out", cert], { stdio: "ignore" });
  return { cert: await readFile(cert), key: await readFile(key) };
}

test("TLS replays negotiated protocol, peer identity and plaintext after shutdown", { timeout: 15000 }, async t => {
  const pair = await certificate(t);
  const server = tls.createServer({ ...pair, ALPNProtocols: ["orders"] }, peer => {
    peer.once("data", data => peer.end(Buffer.concat([Buffer.from("ok:"), data])));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const options = { host: address.address, port: address.port, servername: "localhost",
    ca: pair.cert, ALPNProtocols: ["orders"] };
  async function driver(order = "a") {
    const socket = tls.connect(options, () => socket.write(order));
    const [reply] = await once(socket, "data");
    const value = {
      reply: reply.toString(), authorized: socket.authorized, alpn: socket.alpnProtocol,
      protocol: socket.getProtocol(), subject: socket.getPeerCertificate().subject.CN,
      cipher: socket.getCipher().name, fingerprint: socket.getPeerX509Certificate()?.fingerprint256,
    };
    await once(socket, "close");
    return value;
  }
  const { tape, value } = await recordNodeIO(() => driver()).finally(() => server.close());
  assert.equal(value.reply, "ok:a");
  assert.equal(value.authorized, true);
  assert.equal(value.alpn, "orders");
  assert.equal(value.subject, "localhost");
  assert.ok(value.protocol && value.cipher && value.fingerprint);
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver("b")), { kind: "drift" });
});

test("HTTPS GET replays the response with the server offline", { timeout: 15000 }, async t => {
  const pair = await certificate(t);
  const server = https.createServer(pair, (req, res) => res.end("receipt " + req.url));
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const options = { host: address.address, port: address.port, servername: "localhost",
    agent: false, ca: pair.cert, path: "/order" };
  function driver() {
    return new Promise<string>((resolve, reject) => {
      https.get(options, response => {
        let body = "";
        response.setEncoding("utf8");
        response.on("data", chunk => { body += chunk; });
        response.on("end", () => resolve(body));
        response.on("error", reject);
      }).on("error", reject);
    });
  }
  const { tape, value } = await recordNodeIO(driver).finally(() => server.close());
  assert.equal(value, "receipt /order");
  assert.equal(await replayNodeIO(tape, driver), value);
});

test("TLS replays certificate rejection and checks the requested server name", { timeout: 15000 }, async t => {
  const pair = await certificate(t);
  const server = tls.createServer(pair);
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const options = { host: address.address, port: address.port, ca: pair.cert };
  async function driver(servername: string) {
    const socket = tls.connect({ ...options, servername });
    const [error] = await once(socket, "error");
    return { code: error.code, message: error.message };
  }
  const run = () => driver("mismatch.test");
  const { tape, value } = await recordNodeIO(run).finally(() => server.close());
  assert.equal(value.code, "ERR_TLS_CERT_ALTNAME_INVALID");
  assert.deepEqual(await replayNodeIO(tape, run), value);
  await assert.rejects(replayNodeIO(tape, () => driver("localhost")), { kind: "drift" });
});

test("a TLS server accepts a recorded request without a live client or listener", { timeout: 15000 }, async t => {
  const pair = await certificate(t);
  let notify!: (port: number) => void;
  const ready = new Promise<number>(resolve => { notify = resolve; });
  function driver() {
    return new Promise<string>((resolve, reject) => {
      const server = tls.createServer(pair, peer => {
        assert.ok(peer.encrypted && peer.getProtocol());
        peer.once("data", data => {
          peer.end("accepted");
          server.close(() => resolve(data.toString()));
        });
      });
      server.on("error", reject);
      listen(server, notify);
    });
  }
  const recording = recordNodeIO(driver);
  const port = await ready;
  const client = tls.connect({ host: "127.0.0.1", port, ca: pair.cert, servername: "localhost" });
  client.write("reserve");
  const [reply] = await once(client, "data");
  assert.equal(reply.toString(), "accepted");
  const { value, tape } = await recording;
  assert.equal(value, "reserve");
  assert.ok(!JSON.stringify(tape).includes(pair.key.toString("base64")));
  const occupied = net.createServer();
  occupied.listen(port, "127.0.0.1");
  await once(occupied, "listening");
  try {
    assert.equal(await replayNodeIO(tape, driver), value);
  } finally {
    occupied.close();
  }
});

for (const api of [http, https]) {
  test(`${api === https ? "HTTPS" : "HTTP"} replays an inbound request and checks the response`, { timeout: 15000 }, async t => {
    const pair = api === https ? await certificate(t) : undefined;
    let notify!: (port: number) => void;
    const ready = new Promise<number>(resolve => { notify = resolve; });
    function driver(body = "accepted") {
      return new Promise<string | undefined>((resolve, reject) => {
        const handler: http.RequestListener = (req, res) => {
          res.sendDate = false;
          res.end(body);
          server.close(() => resolve(req.url));
        };
        const server = pair ? https.createServer(pair, handler) : http.createServer(handler);
        server.on("error", reject);
        listen(server, notify);
      });
    }
    const recording = recordNodeIO(() => driver());
    const port = await ready;
    const request = api.get({ host: "127.0.0.1", port, agent: false, path: "/reserve",
      servername: "localhost", ca: pair?.cert });
    const [response] = await once(request, "response");
    const [data] = await once(response, "data");
    assert.equal(data.toString(), "accepted");
    const { value, tape } = await recording;
    assert.equal(value, "/reserve");
    assert.equal(await replayNodeIO(tape, () => driver()), value);
    await assert.rejects(replayNodeIO(tape, () => driver("changed")), { kind: "drift" });
  });
}

test("a deleted Worker replays messages, transferred buffers and thread metadata", { timeout: 10000 }, async t => {
  const { file, log } = await fixture(t, `
    const { parentPort, workerData } = require("node:worker_threads");
    parentPort.once("message", view => {
      view[1] += workerData[0];
      const result = { view, bytes: view.buffer, totals: new Map([["sum", 7n]]) };
      result.self = result;
      parentPort.postMessage(result, [view.buffer]);
    });
  `);
  async function driver(initial = 2, sent = 5) {
    const workerData = new Uint8Array([initial]);
    const worker = new Worker(file, { workerData, transferList: [workerData.buffer], name: "orders" });
    assert.ok(worker instanceof Worker);
    assert.equal(workerData.byteLength, 0);
    await once(worker, "online");
    const id = worker.threadId;
    const name = worker.threadName;
    const view = new Uint16Array([0, sent, 512]);
    worker.postMessage(view, [view.buffer]);
    assert.equal(view.byteLength, 0);
    const [result] = await once(worker, "message");
    assert.equal(result.self, result);
    assert.equal(result.view.buffer, result.bytes);
    const [exit] = await once(worker, "exit");
    return { id, name, result, exit, after: worker.threadId };
  }
  const { value, tape } = await recordNodeIO(() => driver());
  assert.ok(value.id > 0);
  assert.equal(value.name, "orders");
  assert.equal(value.after, -1);
  assert.equal(value.exit, 0);
  assert.equal(value.result.totals.get("sum"), 7n);
  assert.deepEqual(value.result.view, new Uint16Array([0, 7, 512]));
  await rm(file);
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver(9)), { kind: "drift" });
  await assert.rejects(replayNodeIO(tape, () => driver(2, 8)), { kind: "drift" });
  assert.equal(await readFile(log, "utf8"), "ran");
});

test("Worker stdin, stdout and stderr preserve their binary payloads offline", { timeout: 10000 }, async t => {
  const { file, log } = await fixture(t, `
    process.stdin.on("data", bytes => process.stdout.write(bytes));
    process.stdin.on("end", () => process.stderr.write("done"));
  `);
  async function driver(byte = 255) {
    const worker = new Worker(file, { stdin: true, stdout: true, stderr: true });
    const output: Buffer[] = [];
    const errors: Buffer[] = [];
    worker.stdout.on("data", bytes => output.push(bytes));
    worker.stderr.on("data", bytes => errors.push(bytes));
    worker.stdin!.end(Buffer.from([0, byte]));
    const [exit] = await once(worker, "exit");
    return [exit, Buffer.concat(output), Buffer.concat(errors).toString()];
  }
  const { tape, value } = await recordNodeIO(() => driver());
  assert.deepEqual(value, [0, Buffer.from([0, 255]), "done"]);
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver(7)), { kind: "drift" });
  assert.equal(await readFile(log, "utf8"), "ran");
});

test("concurrent Workers replay errors and explicit termination in order", { timeout: 10000 }, async () => {
  async function driver() {
    const events: string[] = [];
    const bad = new Worker('throw new Error("missing order")', { eval: true });
    const waiting = new Worker('setInterval(() => {}, 1000)', { eval: true });
    const failure = new Promise<number>(resolve => {
      bad.on("error", error => events.push(error.message));
      bad.on("exit", code => { events.push("failed"); resolve(code); });
    });
    waiting.on("exit", () => events.push("terminated"));
    await once(waiting, "online");
    const stopped = await waiting.terminate();
    return { events, stopped, failed: await failure };
  }
  const { value, tape } = await recordNodeIO(driver);
  assert.ok(value.events.includes("missing order"));
  assert.equal(value.failed, 1);
  assert.equal(value.stopped, 1);
  assert.deepEqual(await replayNodeIO(tape, driver), value);
});

test("shared Worker memory fails before launching an untracked thread", async t => {
  const { file, log } = await fixture(t, "");
  await assert.rejects(recordNodeIO(() => new Worker(file, {
    workerData: new Uint8Array(new SharedArrayBuffer(4)),
  })), { kind: "invalid" });
  await assert.rejects(readFile(log), { code: "ENOENT" });
});

test("pooled Worker buffers record only visible bytes and replay from different offsets", async () => {
  async function driver(offset: number) {
    const storage = Buffer.alloc(65536, 99);
    storage.write("echo", offset);
    const worker = new Worker(`
      const { parentPort, workerData } = require("node:worker_threads");
      parentPort.postMessage(workerData);
    `, { eval: true, workerData: storage.subarray(offset, offset + 4) });
    const [reply] = await once(worker, "message");
    await once(worker, "exit");
    assert.equal(reply.buffer.byteLength, 4);
    return Buffer.from(reply).toString();
  }
  const { value, tape } = await recordNodeIO(() => driver(45));
  assert.equal(value, "echo");
  assert.ok(JSON.stringify(tape).length < 65536);
  assert.equal(await replayNodeIO(tape, () => driver(400)), value);
});

for (const initial of [true, false]) {
  test(`Worker MessagePort passed via ${initial ? "workerData" : "postMessage"} replays both directions`,
    { timeout: 10000 }, async t => {
      const { file, log } = await fixture(t, `
        const { workerData, parentPort } = require("node:worker_threads");
        function serve({ port }) {
          port.on("message", value => {
            port.postMessage(value + 1);
            if (value === 7) port.close();
          });
        }
        if (workerData) serve(workerData);
        else parentPort.once("message", serve);
      `);
      async function driver(second = 7) {
        const { port1, port2 } = new MessageChannel();
        const worker = new Worker(file, initial ? { workerData: { port: port2 }, transferList: [port2] } : {});
        const exit = once(worker, "exit");
        if (!initial) worker.postMessage({ port: port2 }, [port2]);
        const closed = once(port1, "close");
        port1.postMessage(4);
        const [first] = await once(port1, "message");
        port1.postMessage(second);
        const [last] = await once(port1, "message");
        await closed;
        return [first, last, ...await exit];
      }
      const { value, tape } = await recordNodeIO(() => driver());
      assert.deepEqual(value, [5, 8, 0]);
      await rm(file);
      assert.deepEqual(await replayNodeIO(tape, () => driver()), value);
      await assert.rejects(replayNodeIO(tape, () => driver(8)), { kind: "drift" });
      assert.equal(await readFile(log, "utf8"), "ran");
    });
}

test("two transferred MessagePorts keep separate reply streams", { timeout: 10000 }, async () => {
  async function driver() {
    const a = new MessageChannel();
    const b = new MessageChannel();
    const worker = new Worker(`
      const { workerData } = require("node:worker_threads");
      for (const [name, port] of workerData) {
        port.once("message", value => {
          port.postMessage(name + ":" + value);
          port.close();
        });
      }
    `, {
      eval: true, workerData: new Map([["a", a.port2], ["b", b.port2]]),
      transferList: [a.port2, b.port2],
    });
    const replies = Promise.all([once(a.port1, "message"), once(b.port1, "message"), once(worker, "exit")]);
    b.port1.postMessage("two");
    a.port1.postMessage("one");
    return replies;
  }
  const { tape, value } = await recordNodeIO(driver);
  assert.deepEqual(value, [["a:one"], ["b:two"], [0]]);
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), driver), value);
});

test("worker-created ports retain aliases and check replies after the worker file is gone",
  { timeout: 10000 }, async t => {
    const { file, log } = await fixture(t, `
      const { parentPort, MessageChannel } = require("node:worker_threads");
      const { port1, port2 } = new MessageChannel();
      const message = { peer: port1, lookup: new Map([[port1, port1]]), ordinary: { index: 0 } };
      message.self = message;
      parentPort.postMessage(message, [port1]);
      port2.once("message", request => {
        port2.postMessage(request + 1);
        port2.close();
      });
    `);
    async function driver(request = 5) {
      const worker = new Worker(file);
      const exit = once(worker, "exit");
      const [message] = await once(worker, "message");
      assert.equal(message.self, message);
      assert.equal(message.lookup.get(message.peer), message.peer);
      assert.deepEqual(message.ordinary, { index: 0 });
      const closed = once(message.peer, "close");
      message.peer.postMessage(request);
      const [response] = await once(message.peer, "message");
      await closed;
      return [response, ...await exit];
    }
    const { tape, value } = await recordNodeIO(() => driver());
    assert.deepEqual(value, [6, 0]);
    await rm(file);
    assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), value);
    await assert.rejects(replayNodeIO(tape, () => driver(6)), { kind: "drift" });
    assert.equal(await readFile(log, "utf8"), "ran");
  });

test("ports can transfer new reply channels in both directions", { timeout: 10000 }, async t => {
  const { file, log } = await fixture(t, `
    const { workerData, MessageChannel } = require("node:worker_threads");
    workerData.once("message", ({ reply }) => {
      const { port1, port2 } = new MessageChannel();
      reply.postMessage(new Map([["next", port1]]), [port1]);
      reply.close();
      workerData.close();
      port2.once("message", n => {
        port2.postMessage(n * 2);
        port2.close();
      });
    });
  `);
  async function driver(value = 8) {
    const outer = new MessageChannel();
    const reply = new MessageChannel();
    const worker = new Worker(file, { workerData: outer.port2, transferList: [outer.port2] });
    const exit = once(worker, "exit");
    const closing = Promise.all([once(outer.port1, "close"), once(reply.port1, "close")]);
    outer.port1.postMessage({ reply: reply.port2 }, [reply.port2]);
    const [message] = await once(reply.port1, "message");
    const port = message.get("next");
    const closed = once(port, "close");
    port.postMessage(value);
    const [result] = await once(port, "message");
    await closing;
    await closed;
    return [result, ...await exit];
  }
  const { tape, value } = await recordNodeIO(() => driver());
  assert.deepEqual(value, [16, 0]);
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver(9)), { kind: "drift" });
  assert.equal(await readFile(log, "utf8"), "ran");
});

test("ports queued in separate worker messages keep their own early replies", { timeout: 10000 }, async () => {
  async function driver() {
    const worker = new Worker(`
      const { parentPort, MessageChannel } = require("node:worker_threads");
      for (const label of ["one", "two"]) {
        const { port1, port2 } = new MessageChannel();
        port2.postMessage(label);
        parentPort.postMessage(new Set([port1]), [port1]);
        port2.close();
      }
    `, { eval: true });
    const replies: Promise<unknown>[] = [];
    worker.on("message", ports => {
      const [port] = ports;
      replies.push(once(port, "message"));
    });
    await once(worker, "exit");
    return Promise.all(replies);
  }
  const { tape, value } = await recordNodeIO(driver);
  assert.deepEqual(value, [["one"], ["two"]]);
  assert.deepEqual(await replayNodeIO(tape, driver), value);
});

const workerMemory = { workerMemory: "messages" } as const;

test("shared Worker views replay at successive replies and exit without a worker file",
  { timeout: 10000 }, async t => {
    const { file, log } = await fixture(t, `
      const { workerData: { words, raw }, parentPort } = require("node:worker_threads");
      if (raw !== words.buffer || words.byteOffset !== 4) throw Error("lost shared backing");
      let count = 0;
      parentPort.on("message", amount => {
        Atomics.add(words, 0, amount);
        Atomics.store(words, 1, ++count);
        parentPort.postMessage("done");
        if (count === 2) parentPort.close();
      });
    `);
    async function driver(initial = 1, update = 6, offset = 4) {
      const raw = new SharedArrayBuffer(16);
      const words = new Int32Array(raw, offset, 2);
      Atomics.store(words, 0, initial);
      const worker = new Worker(file, { workerData: { words, raw } });
      const exit = once(worker, "exit");
      worker.postMessage(2);
      await once(worker, "message");
      const first = [...words];
      Atomics.store(words, 0, update);
      worker.postMessage(3);
      await once(worker, "message");
      return [first, [...words], ...await exit];
    }
    const native = await driver();
    const { tape, value } = await recordNodeIO(() => driver(), workerMemory);
    assert.deepEqual(value, [[3, 1], [9, 2], 0]);
    assert.deepEqual(value, native);
    await rm(file);
    assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver(), workerMemory), value);
    await assert.rejects(replayNodeIO(tape, () => driver(5), workerMemory), { kind: "drift" });
    await assert.rejects(replayNodeIO(tape, () => driver(1, 7), workerMemory), { kind: "drift" });
    await assert.rejects(replayNodeIO(tape, () => driver(1, 6, 8), workerMemory), { kind: "drift" });
    await assert.rejects(replayNodeIO(tape, () => driver()), { kind: "invalid" });
    assert.equal(await readFile(log, "utf8"), "ranran");
  });

test("postMessage can introduce shared memory and replay exit-only updates",
  { timeout: 10000 }, async t => {
    const { file } = await fixture(t, `
      const { parentPort } = require("node:worker_threads");
      parentPort.once("message", ({ a, b }) => {
        Atomics.store(a, 0, 42);
        Atomics.store(b, 0, 19);
      });
    `);
    async function driver(alias = false) {
      const a = new Int32Array(new SharedArrayBuffer(4));
      const b = alias ? a : new Int32Array(new SharedArrayBuffer(4));
      const worker = new Worker(file);
      const exit = once(worker, "exit");
      worker.postMessage({ a, b });
      await exit;
      return [a[0], b[0]];
    }
    const { value, tape } = await recordNodeIO(() => driver(), workerMemory);
    assert.deepEqual(value, [42, 19]);
    await rm(file);
    assert.deepEqual(await replayNodeIO(tape, () => driver(), workerMemory), value);
    await assert.rejects(replayNodeIO(tape, () => driver(true), workerMemory), { kind: "drift" });
  });

test("shared Worker memory rejects overlapping owners and blocking waits", async () => {
  const wait = Atomics.wait;
  for (const op of ["wait", "waitAsync", "another worker"]) {
    await assert.rejects(recordNodeIO(() => {
      const words = new Int32Array(new SharedArrayBuffer(4));
      const options = { eval: true, workerData: words };
      new Worker("", options);
      if (op === "wait") Atomics.wait(words, 0, 0, 1);
      else if (op === "waitAsync") Reflect.get(Atomics, "waitAsync")(words, 0, 0, 1);
      else new Worker("", options);
    }, workerMemory), { kind: "invalid" });
    assert.equal(Atomics.wait, wait);
  }
});

test("shared Worker replay validates snapshot size before modifying the target buffer", async () => {
  async function driver(words: Int32Array) {
    const worker = new Worker(`
      const { workerData } = require("node:worker_threads");
      Atomics.store(workerData, 0, 42);
    `, { eval: true, workerData: words });
    await once(worker, "exit");
    return words[0];
  }
  const words = () => new Int32Array(new SharedArrayBuffer(4));
  const { tape, value } = await recordNodeIO(() => driver(words()), workerMemory);
  assert.equal(value, 42);
  const snapshot = tape.calls.find(entry => entry.data.includes('"bytes"'));
  assert.ok(snapshot);
  snapshot.data = JSON.stringify(["array", [["bytes", "AA=="]]]);
  const target = words();
  await assert.rejects(replayNodeIO(tape, () => driver(target), workerMemory), { kind: "invalid" });
  assert.equal(target[0], 0);
});

test("shared Worker replay rejects an unannounced parent write before restoring a reply", async () => {
  async function driver(change: boolean) {
    const words = new Int32Array(new SharedArrayBuffer(4));
    const worker = new Worker(`
      const { parentPort, workerData } = require("node:worker_threads");
      Atomics.store(workerData, 0, 9);
      parentPort.postMessage("done");
    `, { eval: true, workerData: words });
    const exit = once(worker, "exit");
    if (change) Atomics.store(words, 0, 7);
    await exit;
    return words[0];
  }
  const { tape } = await recordNodeIO(() => driver(false), workerMemory);
  await assert.rejects(replayNodeIO(tape, () => driver(true), workerMemory), { kind: "drift" });
});

test("growable shared Worker memory keeps fixed and tracking views across parent and worker growth",
  { timeout: 10000 }, async t => {
    const { file, log } = await fixture(t, `
      const { parentPort, workerData: { words, fixed, marker } } = require("node:worker_threads");
      parentPort.once("message", () => {
        words.buffer.grow(8);
        words[1] = words[0] + marker[0];
        parentPort.postMessage([words.length, fixed.length]);
        parentPort.once("message", () => {
          words.buffer.grow(16);
          words[3] = words[1] + words[2];
          marker[0]++;
          parentPort.close();
        });
      });
    `);
    async function driver(limit = 16, parentSize = 12, track = true) {
      const raw = new SharedArrayBuffer(4, { maxByteLength: limit });
      const words = track ? new Int32Array(raw) : new Int32Array(raw, 0, 1);
      const fixed = new Int32Array(raw, 0, 1);
      const marker = new Uint8Array(new SharedArrayBuffer(1));
      words[0] = 2;
      marker[0] = 3;
      const worker = new Worker(file, { workerData: { words, fixed, marker } });
      const exit = once(worker, "exit");
      worker.postMessage("first");
      const [reply] = await once(worker, "message");
      const first = [...words];
      raw.grow(parentSize);
      words[2] = 7;
      worker.postMessage("next");
      await exit;
      return [reply, first, [...words], [...fixed], marker[0]];
    }
    const native = await driver();
    const { tape, value } = await recordNodeIO(() => driver(), workerMemory);
    assert.deepEqual(native, [[2, 1], [2, 5], [2, 5, 7, 12], [2], 4]);
    assert.deepEqual(value, native);
    await rm(file);
    assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver(), workerMemory), native);
    await assert.rejects(replayNodeIO(tape, () => driver(20), workerMemory), { kind: "drift" });
    await assert.rejects(replayNodeIO(tape, () => driver(16, 16), workerMemory), { kind: "drift" });
    await assert.rejects(replayNodeIO(tape, () => driver(16, 12, false), workerMemory), { kind: "drift" });
    assert.equal(await readFile(log, "utf8"), "ranran");
  });

test("invalid growth cannot resize a valid sibling buffer during replay", async () => {
  const pair = () => [4, 4].map(size => new SharedArrayBuffer(size, { maxByteLength: 8 }));
  async function driver(buffers: SharedArrayBuffer[]) {
    const worker = new Worker(`
      const { parentPort } = require("node:worker_threads");
      parentPort.once("message", buffers => buffers.forEach(buffer => buffer.grow(8)));
    `, { eval: true });
    const exit = once(worker, "exit");
    await once(worker, "online");
    worker.postMessage(buffers);
    await exit;
    return buffers.map(buffer => buffer.byteLength);
  }
  const { tape, value } = await recordNodeIO(() => driver(pair()), workerMemory);
  assert.deepEqual(value, [8, 8]);
  assert.deepEqual(await replayNodeIO(tape, () => driver(pair()), workerMemory), value);
  const lengths = tape.calls.find(entry => entry.data === '["array",[8,8]]');
  assert.ok(lengths);
  for (const size of [3, 9, 4.5]) {
    lengths.data = JSON.stringify(["array", [8, size]]);
    const targets = pair();
    await assert.rejects(replayNodeIO(tape, () => driver(targets), workerMemory), { kind: "invalid" });
    assert.deepEqual(targets.map(buffer => buffer.byteLength), [4, 4]);
  }
});

test("shared Worker memory follows nested port transfers and checks parent writes at each handoff",
  { timeout: 10000 }, async t => {
    const { file, log } = await fixture(t, `
      const { MessageChannel, workerData: { words, request } } = require("node:worker_threads");
      request.once("message", ({ reply }) => {
        words.buffer.grow(8);
        words[1] = words[0] + 1;
        const { port1, port2 } = new MessageChannel();
        reply.postMessage(port1, [port1]);
        port2.once("message", amount => {
          words[1] += words[0] + amount;
          port2.postMessage("done");
          port2.close();
          request.close();
          reply.close();
        });
      });
    `);
    async function driver(initial = 3, update = 5, amount = 2) {
      const words = new Int32Array(new SharedArrayBuffer(4, { maxByteLength: 8 }));
      const request = new MessageChannel();
      const reply = new MessageChannel();
      const worker = new Worker(file, {
        workerData: { words, request: request.port2 }, transferList: [request.port2],
      });
      const exit = once(worker, "exit");
      const closed = Promise.all([once(request.port1, "close"), once(reply.port1, "close")]);
      await once(worker, "online");
      words[0] = initial;
      request.port1.postMessage({ reply: reply.port2 }, [reply.port2]);
      const [next] = await once(reply.port1, "message");
      const first = [...words];
      const done = once(next, "close");
      words[0] = update;
      next.postMessage(amount);
      const [response] = await once(next, "message");
      const last = [...words];
      await Promise.all([closed, done]);
      return [first, response, last, ...await exit];
    }
    const native = await driver();
    assert.deepEqual(native, [[3, 4], "done", [5, 11], 0]);
    const { value, tape } = await recordNodeIO(() => driver(), workerMemory);
    assert.deepEqual(value, native);
    await rm(file);
    assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver(), workerMemory), native);
    await assert.rejects(replayNodeIO(tape, () => driver(4), workerMemory), { kind: "drift" });
    await assert.rejects(replayNodeIO(tape, () => driver(3, 6), workerMemory), { kind: "drift" });
    await assert.rejects(replayNodeIO(tape, () => driver(3, 5, 1), workerMemory), { kind: "drift" });
    assert.equal(await readFile(log, "utf8"), "ranran");
  });

test("worker-created ports pick up memory introduced by a later Worker.postMessage", async t => {
  const { file } = await fixture(t, `
    const { MessageChannel, parentPort } = require("node:worker_threads");
    const { port1, port2 } = new MessageChannel();
    parentPort.postMessage(port1, [port1]);
    parentPort.once("message", words => {
      port2.once("message", n => {
        words[0] += n;
        port2.postMessage("ready");
        port2.once("message", () => port2.close());
      });
    });
  `);
  async function driver() {
    const words = new Int32Array(new SharedArrayBuffer(4));
    const worker = new Worker(file);
    const exit = once(worker, "exit");
    const [port] = await once(worker, "message");
    const closed = once(port, "close");
    words[0] = 6;
    worker.postMessage(words);
    port.postMessage(4);
    await once(port, "message");
    const stock = words[0];
    port.postMessage("close");
    await Promise.all([closed, exit]);
    return stock;
  }
  const { tape, value } = await recordNodeIO(driver, workerMemory);
  assert.equal(value, 10);
  await rm(file);
  assert.equal(await replayNodeIO(tape, driver, workerMemory), value);
});

test("a relayed port cannot register a cloned shared buffer as a parent-owned store", async () => {
  await assert.rejects(recordNodeIO(async () => {
    const { port1, port2 } = new MessageChannel();
    const worker = new Worker('require("node:worker_threads").workerData.once("message", () => {})',
      { eval: true, workerData: port2, transferList: [port2] });
    port1.postMessage(new SharedArrayBuffer(4));
    await once(worker, "exit");
  }, workerMemory), { kind: "invalid" });
});

test("shared Worker memory rejects worker-owned memory", async () => {
  await assert.rejects(recordNodeIO(async () => {
    const worker = new Worker(`
      require("node:worker_threads").parentPort.postMessage(new SharedArrayBuffer(4));
    `, { eval: true });
    await once(worker, "exit");
  }, workerMemory), { kind: "invalid" });
});

function hostGate() {
  let start!: () => void;
  const gate = new Promise<void>(resolve => { start = resolve; })
    .then(() => new Promise<void>(resolve => setTimeout(resolve, 60)));
  return () => { start(); return gate; };
}

test("DNS and child callbacks retain delayed audits without live replay", async t => {
  const options = { settleTimeoutMs: 3000 };
  for (const kind of ["dns", "exec", "ipc"]) {
    const { file, log } = await fixture(t, kind === "ipc"
      ? 'process.once("message", () => process.disconnect());'
      : 'process.stdout.write("paid");');
    const audit = file + ".audit";
    const driver = (suffix = "") => {
      const wait = hostGate();
      async function save(message: string) {
        await wait();
        await writeFile(audit, message + suffix);
      }
      return () => {
        if (kind === "dns") {
          dns.lookup("127.0.0.1", 4, (error, address, family) => {
            assert.ifError(error);
            return save(address + "/" + family);
          });
        } else if (kind === "exec") {
          execFile(process.execPath, [file], (error, stdout) => {
            assert.ifError(error);
            return save(stdout);
          });
        } else {
          const child = fork(file, [], { silent: true });
          child.send("paid", error => {
            assert.ifError(error);
            return save("sent");
          });
        }
      };
    };
    const { tape } = await recordNodeIO(driver(), options);
    assert.equal(await readFile(audit, "utf8"), kind === "dns" ? "127.0.0.1/4" : kind === "exec" ? "paid" : "sent");
    await rm(file);
    await rm(audit);
    await replayNodeIO(tape, driver(), options);
    await assert.rejects(replayNodeIO(tape, driver("changed"), options), { kind: "drift" });
    await assert.rejects(readFile(audit), { code: "ENOENT" });
    if (kind !== "dns") assert.equal(await readFile(log, "utf8"), "ran");
  }
});

test("Worker and child listeners retain pending writes, receiver, once and listener order", async t => {
  const options = { settleTimeoutMs: 3000 };
  for (const kind of ["worker", "child"]) {
    const { file, log } = await fixture(t, kind === "worker"
      ? 'const {parentPort} = require("node:worker_threads"); parentPort.postMessage("a"); parentPort.postMessage("b");'
      : 'process.send("a"); process.send("b");');
    const audit = file + ".audit";
    const driver = (suffix = "") => {
      const wait = hostGate();
      return () => {
        const source = kind === "worker" ? new Worker(file) : fork(file, [], { silent: true });
        const order: string[] = [];
        const removed = (message: string) => order.push("removed:" + message);
        source.on("message", removed);
        source.prependOnceListener("message", async function (this: unknown, message: string) {
          assert.equal(this, source);
          order.push("first:" + message);
          source.off("message", removed);
          await wait();
          await writeFile(audit, message + suffix);
        });
        source.on("message", message => order.push("last:" + message));
        return order;
      };
    };
    const { tape, value } = await recordNodeIO(driver(), options);
    assert.deepEqual(value, ["first:a", "removed:a", "last:a", "last:b"]);
    assert.equal(await readFile(audit, "utf8"), "a");
    await rm(file);
    await rm(audit);
    assert.deepEqual(await replayNodeIO(tape, driver(), options), value);
    await assert.rejects(replayNodeIO(tape, driver("changed"), options), { kind: "drift" });
    await assert.rejects(readFile(audit), { code: "ENOENT" });
    assert.equal(await readFile(log, "utf8"), "ran");
  }
});

test("Worker errors notify monitors first and still reject without an error listener", async () => {
  const options = { settleTimeoutMs: 3000 };
  function driver(handled: boolean) {
    return () => {
      const events: string[] = [];
      const worker = new Worker('throw Error("order failed")', { eval: true });
      worker.on(errorMonitor, error => events.push("monitor:" + error.message));
      if (handled) worker.once("error", error => events.push("error:" + error.message));
      return events;
    };
  }
  const { tape, value } = await recordNodeIO(driver(true), options);
  assert.deepEqual(value, ["monitor:order failed", "error:order failed"]);
  assert.deepEqual(await replayNodeIO(tape, driver(true), options), value);
  await assert.rejects(recordNodeIO(driver(false), options), /order failed/);
});

test("an unresolved async Worker exit listener reaches the settlement deadline", async () => {
  const options = { settleTimeoutMs: 250 };
  const driver = () => {
    const worker = new Worker("", { eval: true });
    worker.once("exit", () => new Promise<void>(() => {}));
    return once(worker, "exit");
  };
  await assert.rejects(recordNodeIO(driver, options), { kind: "pending" });
});

test("TCP and UDP close listeners keep the run open until the audit settles", async t => {
  const options = { settleTimeoutMs: 3000 };
  const dir = await mkdtemp(join(tmpdir(), "tenkei-listener-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  for (const kind of ["tcp", "udp"]) {
    const audit = join(dir, kind);
    function driver() {
      const wait = hostGate();
      return () => {
        const closed = async () => {
          await wait();
          await writeFile(audit, kind);
        };
        if (kind === "tcp") {
          const server = net.createServer();
          server.listen(0, "127.0.0.1", () => server.close(closed));
        } else {
          const socket = dgram.createSocket("udp4");
          socket.bind(0, "127.0.0.1", () => socket.close(closed));
        }
      };
    }
    const { tape } = await recordNodeIO(driver(), options);
    assert.equal(await readFile(audit, "utf8"), kind);
    await rm(audit);
    await replayNodeIO(tape, driver(), options);
    await assert.rejects(readFile(audit), { code: "ENOENT" });
  }
});

test("UDP send and TCP connection count callbacks wait for their returned promises", async () => {
  const options = { settleTimeoutMs: 3000 };
  for (const kind of ["udp", "tcp"]) {
    const receiver = kind === "udp" ? dgram.createSocket("udp4") : undefined;
    if (receiver) {
      receiver.bind(0, "127.0.0.1");
      await once(receiver, "listening");
    }
    const port = receiver?.address().port;
    const writes: number[] = [];
    const driver = (offset = 0) => {
      const wait = hostGate();
      return (io: IOContext) => {
        const save = async (count: number) => {
          await wait();
          await io.call("audit", count + offset, () => writes.push(count));
        };
        if (kind === "udp") {
          const socket = dgram.createSocket("udp4");
          socket.send("paid", port!, "127.0.0.1", (error, bytes) => {
            socket.close();
            assert.ifError(error);
            return save(bytes);
          });
        } else {
          const server = net.createServer();
          server.listen(0, "127.0.0.1", () => server.getConnections((error, count) => {
            server.close();
            assert.ifError(error);
            return save(count);
          }));
        }
      };
    };
    const { tape } = await recordNodeIO(driver(), options).finally(() => receiver?.close());
    await replayNodeIO(tape, driver(), options);
    await assert.rejects(replayNodeIO(tape, driver(1), options), { kind: "drift" });
    assert.deepEqual(writes, [kind === "udp" ? 4 : 0]);
  }
});
