import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createServer, type ServerResponse } from "node:http";
import test from "node:test";
import { recordNodeIO, replayNodeIO } from "./node-io.ts";
import { IOReplayError, recordIO, replayIO, type IOContext } from "./io.ts";

const failure = (kind: IOReplayError["kind"]) => (error: unknown) =>
  error instanceof IOReplayError && error.kind === kind;

test("real fetch replays POST bytes, metadata, null bodies and network failures offline", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "fetch");
  let hits = 0;
  const server = createServer(async (req, res) => {
    hits++;
    if (req.url === "/broken") return res.destroy();
    if (req.url === "/empty") return res.writeHead(204).end();
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    assert.deepEqual(Buffer.concat(chunks), Buffer.from([128, 255, 0]));
    assert.equal(req.headers.authorization, "Bearer hidden");
    res.writeHead(409, "Conflict", { "x-result": "ok", "set-cookie": "session=private" });
    res.end(Buffer.from([0, 254, 128, 42]));
  });
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const origin = `http://127.0.0.1:${address.port}`;
  const url = origin + "/post?token=redacted";
  const post = (byte = 128) => fetch(url, {
    method: "POST", body: new Uint8Array([byte, 255, 0]), headers: { authorization: "Bearer hidden" },
  });
  async function driver() {
    const response = await post();
    assert.equal(response.status, 409);
    assert.equal(response.statusText, "Conflict");
    assert.equal(response.url, url);
    assert.equal(response.headers.get("x-result"), "ok");
    assert.equal(response.headers.has("set-cookie"), false);
    assert.deepEqual([...new Uint8Array(await response.clone().arrayBuffer())], [0, 254, 128, 42]);
    assert.equal((await fetch(origin + "/empty")).body, null);
    await assert.rejects(fetch(origin + "/broken"), TypeError);
    return await response.arrayBuffer();
  }
  const recorded = await recordIO(driver).finally(() => new Promise<void>(resolve => server.close(() => resolve())));
  assert.equal(hits, 3);
  await assert.rejects(fetch(origin), TypeError);
  const json = JSON.stringify(recorded.tape);
  assert.doesNotMatch(json, /hidden|private|redacted|session=|127\.0\.0\.1/);
  const tape = JSON.parse(json);
  assert.deepEqual(await replayIO(tape, driver), recorded.value);
  await assert.rejects(replayIO(tape, () => post(129)), failure("drift"));
  await assert.rejects(replayIO(tape, () => fetch(url)), failure("drift"));
  assert.deepEqual(Object.getOwnPropertyDescriptor(globalThis, "fetch"), original);
});

test("concurrent calls replay in recorded completion order, including failures and duplicate keys", async () => {
  let live = 0;
  const driver = async (io: IOContext) => {
    const order: string[] = [];
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    const first = io.call("lookup", 1, async () => {
      live++;
      await gate;
      return { id: 42n, data: new Uint8Array([255, 0]), absent: undefined };
    }).then(value => { order.push("first"); return value; });
    const second = io.call("lookup", 1, () => {
      live++;
      throw Object.assign(new RangeError("missing", { cause: new Error("row") }), { code: "EMPTY" });
    }).catch(error => {
      assert.ok(error instanceof RangeError);
      assert.equal(error.message, "missing");
      assert.equal(Reflect.get(error, "code"), "EMPTY");
      assert.deepEqual(error.cause, new Error("row"));
      order.push("second");
      release();
    });
    await second;
    return { order, value: await first };
  };
  const { tape, value } = await recordIO(driver);
  assert.deepEqual(value.order, ["second", "first"]);
  assert.deepEqual(await replayIO(JSON.parse(JSON.stringify(tape)), driver), value);
  assert.equal(live, 2);
  tape.calls[0].finish = tape.calls[1].finish;
  await assert.rejects(replayIO(tape, driver), failure("invalid"));
});

test("typed external operations use a codec and never run a live callback on replay", async () => {
  let writes = 0;
  const write = (io: IOContext, id = 5) => io.call("write", { id }, () => {
    writes++;
    return new Date(12345);
  }, {
    encode: value => value.getTime(),
    decode(data) {
      assert.equal(typeof data, "number");
      return new Date(Number(data));
    },
  });
  const { tape } = await recordIO(io => write(io));
  assert.equal((await replayIO(tape, io => write(io))).getTime(), 12345);
  await assert.rejects(replayIO(tape, () => 1), failure("unused"));
  await assert.rejects(replayIO(tape, io => write(io, 42).catch(() => {})), failure("drift"));
  await assert.rejects(replayIO(tape, async io => {
    await write(io);
    await write(io);
  }), failure("exhausted"));
  assert.equal(writes, 1);
});

test("scopes reject overlap, leaked handles, malformed tapes and detached work", async () => {
  const original = fetch;
  const { value, tape } = await recordIO(async io => {
    await assert.rejects(recordIO(() => {}), failure("busy"));
    return { io, fetch };
  });
  await assert.rejects(value.fetch("https://example.test"), failure("closed"));
  await assert.rejects(value.io.call("late", null, () => 1), failure("closed"));
  await assert.rejects(replayIO({ ...tape, version: 2 }, () => {}), failure("invalid"));
  await assert.rejects(recordIO(io => {
    void io.call("later", null, () => 1).catch(() => {});
  }), failure("pending"));
  await assert.rejects(recordIO(() => { throw new Error("driver failed"); }), /driver failed/);
  assert.equal(fetch, original);
});

test("concurrent HTTP requests replay the fast response before the slow one without a server", async () => {
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  const server = createServer(async (req, res) => {
    if (req.url === "/slow") await gate;
    res.end(req.url);
  });
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const origin = `http://127.0.0.1:${address.port}`;
  const driver = async () => {
    const order: string[] = [];
    const slow = fetch(origin + "/slow").then(response => order.push(response.url));
    const fast = await fetch(origin + "/fast");
    order.push(fast.url);
    release();
    await slow;
    return order;
  };
  const recorded = await recordIO(driver).finally(() => new Promise<void>(resolve => server.close(() => resolve())));
  assert.deepEqual(recorded.value, [origin + "/fast", origin + "/slow"]);
  assert.deepEqual(await replayIO(recorded.tape, driver), recorded.value);
});

test("pre-aborted requests replay DOMException and invalid adapter inputs never start live writes", async () => {
  const driver = async () => {
    await assert.rejects(fetch("data:text/plain,ok", { signal: AbortSignal.abort() }),
      error => error instanceof DOMException && error.name === "AbortError");
  };
  const recorded = await recordIO(driver);
  await replayIO(recorded.tape, driver);
  let writes = 0;
  await assert.rejects(recordIO(io => io.call("write", new Map(), () => writes++)), failure("invalid"));
  assert.equal(writes, 0);
});

test("replay works with host fetch removed and restores its absence on drift", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "fetch");
  assert.ok(original);
  const run = (lang: string) => fetch("data:text/plain,hello", { headers: { "accept-language": lang } });
  const { tape } = await recordIO(() => run("en"));
  try {
    Reflect.deleteProperty(globalThis, "fetch");
    assert.equal(await (await replayIO(tape, () => run("en"))).text(), "hello");
    assert.equal(typeof fetch, "undefined");
    await assert.rejects(replayIO(tape, () => run("ja")), failure("drift"));
    assert.equal(typeof fetch, "undefined");
  } finally {
    Object.defineProperty(globalThis, "fetch", original);
  }
});

test("Node Buffer results preserve binary methods during offline replay", async () => {
  const { tape } = await recordIO(io => io.call("bytes", null, () => Buffer.from([0, 255])));
  const bytes = await replayIO(JSON.parse(JSON.stringify(tape)), io =>
    io.call<Buffer>("bytes", null, () => assert.fail("unexpected read")));
  assert.ok(Buffer.isBuffer(bytes));
  assert.equal(bytes.readUInt16LE(), 65280);
});

test("legacy fetch tapes still replay buffered bodies", async () => {
  const tape = JSON.parse(readFileSync(new URL("../fixtures/io-v1-fetch.json", import.meta.url), "utf8"));
  const response = await replayIO(tape, () => fetch("data:text/plain,legacy"));
  assert.equal(await response.clone().text(), "legacy");
  assert.equal(await response.text(), "legacy");
});

for (const node of [false, true]) {
  test(`${node ? "Node" : "portable"} fetch replays an event stream gated by a second request`, async () => {
    let stream: ServerResponse;
    const hits: string[] = [];
    const server = createServer((req, res) => {
      hits.push(req.url!);
      if (req.url === "/events") {
        stream = res;
        res.writeHead(200, { "content-type": "text/event-stream" });
        res.write("data: first\n\n");
      } else {
        stream.end("data: second\n\n");
        res.writeHead(204).end();
      }
    });
    await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    const origin = `http://127.0.0.1:${address.port}`;
    const driver = async () => {
      const response = await fetch(origin + "/events", { signal: AbortSignal.timeout(5000) });
      const reader = response.body!.getReader();
      const decoder = new TextDecoder();
      const first = decoder.decode((await reader.read()).value);
      const next = reader.read();
      const ack = await fetch(origin + "/ack", { method: "POST", body: first });
      const second = decoder.decode((await next).value);
      return [first, ack.status, second, (await reader.read()).done];
    };
    const recorded = await (node ? recordNodeIO(driver) : recordIO(driver)).finally(() => {
      server.closeAllConnections();
      return new Promise<void>(resolve => server.close(() => resolve()));
    });
    assert.deepEqual(hits, ["/events", "/ack"]);
    assert.deepEqual(recorded.value, ["data: first\n\n", 204, "data: second\n\n", true]);
    const tape = JSON.parse(JSON.stringify(recorded.tape));
    assert.deepEqual(await (node ? replayNodeIO(tape, driver) : replayIO(tape, driver)), recorded.value);
    const early = async () => (await fetch(origin + "/events")).body!.cancel();
    await assert.rejects(node ? replayNodeIO(tape, early) : replayIO(tape, early), failure("drift"));
  });
}

test("cancel a pending fetch read, match the reason and never reopen the live stream", async () => {
  let closed!: () => void;
  const stopped = new Promise<void>(resolve => { closed = resolve; });
  const server = createServer((_req, res) => {
    res.on("close", closed);
    res.write(Buffer.of(0, 255));
  });
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const driver = async (reason: string) => {
    const response = await fetch(`http://127.0.0.1:${address.port}`, { signal: AbortSignal.timeout(5000) });
    const reader = response.body!.getReader();
    const first = await reader.read();
    const pending = reader.read();
    await Promise.resolve();
    await reader.cancel(reason);
    return [[...first.value!], (await pending).done];
  };
  const { value, tape } = await recordIO(() => driver("stop-private")).finally(async () => {
    await stopped;
    server.closeAllConnections();
    await new Promise<void>(resolve => server.close(() => resolve()));
  });
  assert.deepEqual(value, [[0, 255], true]);
  assert.doesNotMatch(JSON.stringify(tape), /stop-private/);
  assert.deepEqual(await replayIO(tape, () => driver("stop-private")), value);
  await assert.rejects(replayIO(tape, () => driver("another")), failure("drift"));
});

test("fetch replays an error after a successful partial read", async () => {
  let stream: ServerResponse;
  const server = createServer((_req, res) => {
    stream = res;
    res.write("part");
  });
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const driver = async (io: IOContext) => {
    const response = await fetch(`http://127.0.0.1:${address.port}`, { signal: AbortSignal.timeout(5000) });
    const reader = response.body!.getReader();
    const first = new TextDecoder().decode((await reader.read()).value);
    await io.call("disconnect", null, () => { stream.destroy(); });
    await assert.rejects(reader.read(), TypeError);
    return first;
  };
  const { value, tape } = await recordIO(driver).finally(() => new Promise<void>(resolve => server.close(() => resolve())));
  assert.equal(value, "part");
  assert.equal(await replayIO(tape, driver), value);
});

test("fetch replays BYOB reads and clones", async () => {
  const driver = async () => {
    const response = await fetch("data:text/plain,abc");
    const copy = response.clone();
    const reader = response.body!.getReader({ mode: "byob" });
    const result = [];
    for (;;) {
      const chunk = await reader.read(new Uint8Array(2));
      if (chunk.done) break;
      result.push(...chunk.value);
    }
    assert.equal(await copy.text(), "abc");
    return result;
  };
  const { value, tape } = await recordIO(driver);
  assert.deepEqual(value, [97, 98, 99]);
  assert.deepEqual(await replayIO(tape, driver), value);
});

test("a fetch signal aborted between reads rejects the stream and a missing abort changes replay", async () => {
  const server = createServer((_req, res) => { res.write("start"); });
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const driver = async (abort: boolean, inFlight = false, reason?: Error) => {
    const controller = new AbortController();
    const response = await fetch(`http://127.0.0.1:${address.port}`, {
      signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]),
    });
    const reader = response.body!.getReader();
    assert.equal(new TextDecoder().decode((await reader.read()).value), "start");
    const pending = inFlight ? reader.read() : undefined;
    if (pending) await Promise.resolve();
    if (abort) controller.abort(reason);
    return (pending ?? reader.read()).catch(error => error.name);
  };
  const during = await recordIO(() => driver(true, true));
  const { value, tape } = await recordIO(() => driver(true)).finally(() => {
    server.closeAllConnections();
    return new Promise<void>(resolve => server.close(() => resolve()));
  });
  assert.equal(value, "AbortError");
  assert.equal(await replayIO(tape, () => driver(true)), "AbortError");
  await assert.rejects(replayIO(tape, () => driver(false)), failure("drift"));
  assert.equal(during.value, "AbortError");
  assert.equal(await replayIO(during.tape, () => driver(true, true)), "AbortError");
  await assert.rejects(replayIO(during.tape, () => driver(true, true, new Error("different"))), failure("drift"));
});

test("leaving a fetch body unread or cancelling with an unsupported value closes the peer", { timeout: 10000 }, async () => {
  let count = 0;
  let allClosed!: () => void;
  const closed = new Promise<void>(resolve => { allClosed = resolve; });
  const server = createServer((_req, res) => {
    res.on("close", () => { if (++count === 2) allClosed(); });
    res.write("open");
  });
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const open = () => fetch(`http://127.0.0.1:${address.port}`);
  try {
    const { value, tape } = await recordIO(async () => (await open()).status);
    assert.equal(value, 200);
    assert.equal(await replayIO(tape, async () => (await open()).status), 200);
    await assert.rejects(recordIO(async () => (await open()).body!.cancel(new Map())), failure("invalid"));
    await closed;
  } finally {
    server.closeAllConnections();
    await new Promise<void>(resolve => server.close(() => resolve()));
  }
});

for (const node of [false, true]) {
  test(`${node ? "Node" : "portable"} fetch can read a reply before finishing an upload`, async () => {
    const bytes: number[] = [];
    const server = createServer((req, res) => {
      req.once("data", () => res.write("ready"));
      req.on("data", chunk => bytes.push(...chunk));
      req.on("end", () => res.end("done"));
    });
    await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    const url = `http://127.0.0.1:${address.port}`;
    async function exchange(last = 255) {
      let output!: ReadableStreamDefaultController<Uint8Array>;
      const body = new ReadableStream<Uint8Array>({ start(controller) {
        output = controller;
        controller.enqueue(Uint8Array.of(0));
      } });
      const timer = setTimeout(() => output.error(new Error("No early response")), 3000);
      try {
        const init = { method: "POST", body, duplex: "half" };
        const response = await (node ? fetch(new Request(url, init)) : fetch(url, init));
        const reader = response.body!.getReader();
        const first = await reader.read();
        output.enqueue(Uint8Array.of(last));
        output.close();
        const rest = await reader.read();
        assert.ok((await reader.read()).done);
        return [first, rest].map(chunk => new TextDecoder().decode(chunk.value));
      } finally {
        clearTimeout(timer);
      }
    }
    const recorded = await (node ? recordNodeIO(() => exchange()) : recordIO(() => exchange())).finally(() => {
      server.closeAllConnections();
      return new Promise<void>(resolve => server.close(() => resolve()));
    });
    assert.deepEqual(bytes, [0, 255]);
    assert.deepEqual(recorded.value, ["ready", "done"]);
    const tape = JSON.parse(JSON.stringify(recorded.tape));
    const replay = (last: number) => node
      ? replayNodeIO(tape, () => exchange(last))
      : replayIO(tape, () => exchange(last));
    assert.deepEqual(await replay(255), recorded.value);
    await assert.rejects(replay(254), failure("drift"));
  });
}

test("parallel fetches replay in the order readers receive their responses", async () => {
  const server = createServer((req, res) => res.end(req.url));
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const urls = Array.from({ length: 8 }, (_, i) => `http://127.0.0.1:${address.port}/${i}`);
  const driver = () => Promise.all(urls.map(async url => (await fetch(url)).text()));
  const recorded = await recordIO(driver).finally(() => {
    server.closeAllConnections();
    return new Promise<void>(resolve => server.close(() => resolve()));
  });
  assert.deepEqual(recorded.value, urls.map(url => new URL(url).pathname));
  for (let i = 0; i < 5; i++) assert.deepEqual(await replayIO(recorded.tape, driver), recorded.value);
});

test("settlement preserves the outstanding effects of a failed batch and their finish order", async () => {
  const options = { settleTimeoutMs: 2000 };
  let hits = 0;
  const events: string[] = [];
  const drive = async (io: IOContext, key = "stock") => {
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    const slow = io.call(key, 1, async () => {
      hits++;
      await gate;
      return "available";
    }).then(value => events.push(value));
    const fast = io.call("reserve", 1, () => {
      hits++;
      throw Error("rejected");
    });
    try {
      await Promise.all([slow, fast]);
    } catch (error) {
      events.push((error as Error).message);
      release();
    }
  };
  const { tape } = await recordIO(drive, options);
  assert.deepEqual(events, ["rejected", "available"]);
  assert.deepEqual(tape.calls.map(({ finish, outcome }) => [finish, outcome]), [[1, "return"], [0, "throw"]]);
  events.length = 0;
  await replayIO(tape, drive, options);
  assert.deepEqual(events, ["rejected", "available"]);
  await assert.rejects(replayIO(tape, io => drive(io, "other"), options), failure("drift"));
  assert.equal(hits, 2);
});

test("a bounded wait rejects stuck effects and releases the scope without saving partial results", async () => {
  const original = fetch;
  for (const settleTimeoutMs of [0, -1, NaN, Infinity, 1.5, 2 ** 31]) {
    let ran = false;
    await assert.rejects(recordIO(() => { ran = true; }, { settleTimeoutMs }));
    assert.equal(ran, false);
  }
  let release!: () => void;
  const stuck = new Promise<void>(resolve => { release = resolve; });
  let late!: Promise<void>;
  await assert.rejects(recordIO(io => {
    late = io.call("slow", null, () => stuck);
    void late.catch(() => {});
  }, { settleTimeoutMs: 30 }), failure("pending"));
  assert.equal(fetch, original);
  release();
  await assert.rejects(late, failure("pending"));
  const { tape } = await recordIO(io => io.call("ready", null, () => 1));
  assert.equal(tape.calls.length, 1);
  assert.equal(await replayIO(tape, io => io.call("ready", null, () => 2)), 1);
});

test("realm timer capture requires an isolated browser context and leaves Node timers intact", async () => {
  const original = globalThis.setTimeout;
  const options = { timers: "realm" as const, settleTimeoutMs: 100 };
  let ran = false;
  const driver = () => { ran = true; };
  await assert.rejects(recordIO(driver, options), failure("invalid"));
  await assert.rejects(replayIO({ version: 1, calls: [] }, driver, options), failure("invalid"));
  assert.equal(globalThis.setTimeout, original);
  assert.equal(ran, false);
});
