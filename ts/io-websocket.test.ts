import assert from "node:assert/strict";
import { once } from "node:events";
import test from "node:test";
import { WebSocketServer, type WebSocket as Peer } from "ws";
import { IOReplayError, recordIO, replayIO } from "./io.ts";
import { recordNodeIO, replayNodeIO } from "./node-io.ts";

async function serve() {
  const server = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  return {
    server,
    url: `ws://127.0.0.1:${address.port}/?key=private`,
    stop: () => new Promise<void>(resolve => server.close(() => resolve())),
  };
}

const drift = (error: unknown) => error instanceof IOReplayError && error.kind === "drift";

for (const node of [false, true]) {
  test(`${node ? "Node" : "portable"} WebSocket replay checks outgoing data and restores events offline`, async () => {
    const { server, url, stop } = await serve();
    const original = globalThis.WebSocket;
    const sent: unknown[] = [];
    server.on("connection", peer => {
      peer.on("message", (bytes, binary) => {
        sent.push(binary ? [...Buffer.from(bytes as Buffer)] : bytes.toString());
        if (sent.length === 3) {
          peer.send("accepted");
          peer.send(Buffer.from([128, 255]));
        }
      });
    });
    function driver(text = "request-only", byte = 255, code = 4001, protocol = "stock", blob = "blob-only") {
      return new Promise<unknown[]>(resolve => {
        const socket = new WebSocket(url, [protocol]);
        const values: unknown[] = [socket instanceof WebSocket, socket.readyState];
        socket.binaryType = "arraybuffer";
        socket.addEventListener("open", event => {
          values.push(event.target === socket, socket.protocol, socket.readyState);
          socket.send(text);
          const bytes = Uint8Array.of(1, 0, byte, 2);
          socket.send(bytes.subarray(1, 3));
          bytes.fill(0);
          socket.send(new Blob([blob]));
          values.push(socket.bufferedAmount > 0);
        }, { once: true });
        socket.onmessage = event => {
          if (typeof event.data === "string") values.push(event.data);
          else {
            values.push([...new Uint8Array(event.data)]);
            socket.close(code, "完了");
            values.push(socket.readyState);
          }
        };
        socket.onclose = event => resolve([...values, socket.readyState, event.code, event.reason, event.wasClean]);
      });
    }
    const recorded = await (node ? recordNodeIO(() => driver()) : recordIO(() => driver())).finally(stop);
    assert.deepEqual(sent, ["request-only", [0, 255], [...Buffer.from("blob-only")]]);
    assert.deepEqual(recorded.value, [true, 0, true, "stock", 1, true, "accepted", [128, 255], 2, 3, 4001, "完了", true]);
    const json = JSON.stringify(recorded.tape);
    assert.doesNotMatch(json, /request-only|private|blob-only|127\.0\.0\.1/);
    const replay = (run: () => Promise<unknown[]>) =>
      node ? replayNodeIO(JSON.parse(json), run) : replayIO(JSON.parse(json), run);
    assert.deepEqual(await replay(() => driver()), recorded.value);
    await assert.rejects(replay(() => driver("changed")), drift);
    await assert.rejects(replay(() => driver(undefined, 254)), drift);
    await assert.rejects(replay(() => driver(undefined, undefined, 4002)), drift);
    await assert.rejects(replay(() => driver(undefined, undefined, undefined, "another")), drift);
    await assert.rejects(replay(() => driver(undefined, undefined, undefined, undefined, "different")), drift);
    assert.equal(globalThis.WebSocket, original);
  });
}

test("two WebSockets replay server-initiated binary events and remote close in order", async () => {
  const { server, url, stop } = await serve();
  const peers = new Map<string, Peer>();
  server.on("connection", peer => {
    peers.set(peer.protocol, peer);
    if (peers.size !== 2) return;
    const first = peers.get("first")!;
    const second = peers.get("second")!;
    first.once("message", () => {
      first.send(Buffer.of(1));
      first.close(4001, "first");
    });
    second.send(Buffer.of(2));
    second.close(4002, "second");
  });
  async function driver() {
    const order: string[] = [];
    let opened!: (socket: WebSocket) => void;
    const ready = new Promise<WebSocket>(resolve => { opened = resolve; });
    await Promise.all([1, 2].map(id => new Promise<void>(resolve => {
      const socket = new WebSocket(new URL(url), id === 1 ? "first" : "second");
      if (id === 1) socket.onopen = () => opened(socket);
      socket.onmessage = event => order.push(`${id}:${event.data instanceof Blob}:${event.data.size}`);
      socket.onclose = event => {
        if (id === 2) void ready.then(first => first.send("next"));
        order.push(`${id}:${event.code}:${event.reason}`);
        resolve();
      };
    })));
    return order;
  }
  const { tape, value } = await recordIO(driver).finally(stop);
  assert.deepEqual(value, ["2:true:1", "2:4002:second", "1:true:1", "1:4001:first"]);
  assert.deepEqual(await replayIO(tape, driver), value);
});

test("a WebSocket connection failure replays without a new connection", async () => {
  const { server, url, stop } = await serve();
  await stop();
  const driver = () => new Promise<unknown[]>(resolve => {
    const socket = new WebSocket(url);
    const events: string[] = [];
    socket.onerror = event => events.push(event.type);
    socket.onclose = event => resolve([...events, event.type, event.code, event.wasClean]);
  });
  const { tape, value } = await recordIO(driver);
  assert.deepEqual(value, ["error", "close", 1006, false]);
  assert.deepEqual(await replayIO(tape, driver), value);
});

test("a malformed WebSocket event fails replay and restores globals", async () => {
  const { server, url, stop } = await serve();
  server.on("connection", peer => peer.close());
  const original = WebSocket;
  const driver = () => new Promise<void>(resolve => {
    const socket = new WebSocket(url);
    socket.onclose = () => resolve();
  });
  const { tape } = await recordIO(driver).finally(stop);
  tape.calls[1]!.data = '["array",["message",42]]';
  await assert.rejects(replayIO(tape, driver), error => error instanceof IOReplayError && error.kind === "invalid");
  assert.equal(WebSocket, original);
});
