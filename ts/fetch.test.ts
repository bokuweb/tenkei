import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import test from "node:test";
import { setImmediate } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { createCampaign } from "./campaign.ts";
import { withOracleClock } from "./clock.ts";
import { FetchFixtureError, withOracleFetch } from "./fetch.ts";

const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: await readFile(resolve(directory, "tenkei_bg.wasm")) });

test("global fetch realizes a Wasm campaign with replayed response ordering and time", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "fetch");
  const observed: string[] = [];
  const outcome = await withOracleClock(() =>
    withOracleFetch(wasm, {
      choices: [1],
      fixtures: [
        {
          request: { url: "https://inventory.example.test/items" },
          response: { status: 200, headers: { "content-type": "application/json" }, body: '{"source":"inventory"}' },
        },
        {
          request: { url: "https://audit.example.test/receipts", method: "POST", body: "record" },
          response: { status: 202, body: "accepted" },
        },
      ],
    }, async (replay) => {
      const campaign = createCampaign(wasm, () => [{
        step: 0, name: "responses", expected: { now: 15, order: ["audit", "inventory"] },
      }], () => async () => {
        await new Promise<void>((resolve) => setTimeout(resolve, 5));
        const inventory = fetch(new URL("https://inventory.example.test:443/items#local"))
          .then(async (response) => {
            assert.equal(response.status, 200);
            assert.equal(response.headers.get("content-type"), "application/json");
            observed.push((await response.json()).source);
          });
        const audit = fetch(new Request("https://audit.example.test/receipts", { method: "post", body: "record" }))
          .then(async (response) => {
            assert.equal(response.status, 202);
            assert.equal(await response.text(), "accepted");
            observed.push("audit");
          });

        assert.equal(await replay.waitOne(), true);
        await audit;
        assert.deepEqual(observed, ["audit"]);
        assert.deepEqual(await replay.waitIdle(), { released: 1, stop: "idle" });
        await inventory;
        assert.deepEqual(replay.released(), [
          "POST https://audit.example.test/receipts", "GET https://inventory.example.test/items",
        ]);
        return { value: { now: Date.now(), order: observed }, reached: [] };
      });
      const result = await campaign.evaluate("fetch-order", { id: "one-fetch", commands: [null] });
      replay.assertConsumed();
      return result;
    }), { now: 10 });
  assert.deepEqual(outcome, { ok: true, value: { reach: {}, violation: null } });
  assert.deepEqual(Object.getOwnPropertyDescriptor(globalThis, "fetch"), original);
});

test("unmatched requests and exhausted fixtures reject without delegating to ambient fetch", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "fetch");
  const trap = () => { throw new Error("network must never be called"); };
  Object.defineProperty(globalThis, "fetch", { configurable: true, writable: true, enumerable: false, value: trap });
  try {
    await withOracleFetch(wasm, {
      fixtures: [{
        request: {
          method: "POST", url: "https://notes.example.test/", body: "item", headers: { "x-fixture": "test" },
        },
        response: { status: 201 },
      }],
    }, async (replay) => {
      const url = "https://notes.example.test/";
      await assert.rejects(fetch(url), { name: "FetchFixtureError", kind: "unmatched" });
      await assert.rejects(fetch(url, { method: "POST", body: "item" }), { kind: "unmatched" });
      const correctHeaders = { "X-Fixture": " test " };
      await assert.rejects(
        fetch(url, { method: "POST", body: "\ufeffitem", headers: correctHeaders }),
        { kind: "unmatched" },
      );
      const pending = fetch(url, { method: "POST", body: "item", headers: correctHeaders });
      await replay.waitIdle();
      assert.equal((await pending).status, 201);
      await assert.rejects(
        fetch(url, { method: "POST", body: "item", headers: correctHeaders }),
        { kind: "exhausted" },
      );
      assert.deepEqual(replay.released(), ["POST https://notes.example.test/"]);
    });
    assert.deepEqual(Object.getOwnPropertyDescriptor(globalThis, "fetch"), {
      configurable: true, writable: true, enumerable: false, value: trap,
    });
  } finally {
    if (original) Object.defineProperty(globalThis, "fetch", original);
    else Reflect.deleteProperty(globalThis, "fetch");
  }
});

test("aborted streaming uploads do not consume fixtures or block subsequent requests", async () => {
  let bodyCancelled = false;
  await withOracleFetch(wasm, {
    choices: [1],
    fixtures: [
      {
        request: { method: "POST", url: "https://upload.example.test/", body: "\ufffd" },
        response: { body: "uploaded" },
      },
      { request: { url: "https://read.example.test/" }, response: { body: "found" } },
    ],
  }, async (replay) => {
    const controller = new AbortController();
    const source = new ReadableStream<Uint8Array>({ cancel() { bodyCancelled = true; } });
    const interrupted = fetch("https://upload.example.test/", {
      method: "POST", body: source, signal: controller.signal, duplex: "half",
    } as RequestInit);
    // Let the fixture matcher start waiting for the upload stream.
    await Promise.resolve();
    const reason = new Error("upload cancelled");
    controller.abort(reason);
    await assert.rejects(interrupted, (error) => error === reason);
    assert.ok(bodyCancelled);
    await assert.rejects(
      fetch("https://upload.example.test/", { method: "POST", body: Uint8Array.of(255) }),
      { kind: "unmatched" },
    );

    const upload = fetch("https://upload.example.test/", { method: "POST", body: "\ufffd" });
    const read = fetch("https://read.example.test/");
    await replay.waitOne();
    assert.equal(await (await read).text(), "found");
    assert.deepEqual(replay.released(), ["GET https://read.example.test/"]);
    await replay.waitIdle();
    assert.equal(await (await upload).text(), "uploaded");
  });
});

test("fixture rejections stay gated and errors restore the exact descriptor", async () => {
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, "fetch");
  const fixtureError = new Error("fixture response failed");
  await assert.rejects(
    withOracleFetch(wasm, {
      fixtures: [{ request: { url: "https://failure.example.test/" }, response: { error: fixtureError } }],
    }, async (replay) => {
      const failure = fetch("https://failure.example.test/");
      let settled = false;
      void failure.catch(() => { settled = true; });
      await Promise.resolve();
      assert.equal(settled, false);
      await replay.waitOne();
      return failure;
    }),
    (error) => error === fixtureError,
  );
  assert.deepEqual(Object.getOwnPropertyDescriptor(globalThis, "fetch"), descriptor);
});

test("overlapping scopes reject and closing cancels pending requests and captured interceptors", async () => {
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, "fetch");
  const bodyError = new Error("body interrupted");
  let expectClosed!: Promise<void>;
  let capture!: typeof fetch;
  await assert.rejects(
    withOracleFetch(wasm, {
      fixtures: [{ request: { url: "https://pending.example.test/" }, response: { body: "pending" } }],
    }, async () => {
      capture = fetch;
      expectClosed = assert.rejects(fetch("https://pending.example.test/"), {
        name: "FetchFixtureError", kind: "closed",
      });
      await assert.rejects(withOracleFetch(wasm, { fixtures: [] }, async () => {}), /already active/);
      throw bodyError;
    }),
    (error) => error === bodyError,
  );
  await expectClosed;
  await assert.rejects(capture("https://pending.example.test/"), { kind: "closed" });
  assert.deepEqual(Object.getOwnPropertyDescriptor(globalThis, "fetch"), descriptor);
  assert.equal(await withOracleFetch(wasm, { fixtures: [] }, async () => "restored"), "restored");
});

test("required requests are observable and a matched request consumes its fixture before release", async () => {
  const url = "https://counter.example.test/";
  await withOracleFetch(wasm, {
    fixtures: [
      { request: { url }, response: { body: "first" } },
      { request: { url }, response: { body: "second" } },
    ],
  }, async (replay) => {
    assert.throws(() => replay.assertConsumed(), (error) =>
      error instanceof FetchFixtureError && error.kind === "unused" && error.message === "Unused fetch fixtures: GET https://counter.example.test/ (2)",
    );
    const alreadyAborted = AbortSignal.abort(new Error("already aborted"));
    await assert.rejects(fetch(url, { signal: alreadyAborted }), (error) => error === alreadyAborted.reason);
    assert.deepEqual(await replay.waitIdle(0), { released: 0, stop: "idle" });

    const controller = new AbortController();
    const cancelled = fetch(url, { signal: controller.signal });
    const verifyCancellation = assert.rejects(cancelled, { name: "AbortError" });
    assert.deepEqual(await replay.waitIdle(0), { released: 0, stop: "turn_limit" });
    controller.abort();
    await verifyCancellation;

    const second = fetch(url);
    await replay.waitOne();
    assert.equal(await (await second).text(), "second");
    replay.assertConsumed();
  });
});

test("discards upload producers when a fetch is already aborted or has no eligible body fixture", async () => {
  const url = "https://storage.example.test/items";
  const cancelReasons: unknown[] = [];
  const stream = () => new ReadableStream<Uint8Array>({
    cancel(reason) { cancelReasons.push(reason); },
  });
  await withOracleFetch(wasm, {
    fixtures: [{ request: { method: "POST", url }, response: { body: "empty body" } }],
  }, async (replay) => {
    const reason = new Error("aborted before matching");
    const before = new Request(url, {
      method: "POST", body: stream(), signal: AbortSignal.abort(reason), duplex: "half",
    } as RequestInit);
    await assert.rejects(fetch(before), (error) => error === reason);
    await setImmediate();
    assert.deepEqual(cancelReasons, [reason]);

    await assert.rejects(fetch(url, {
      method: "POST", body: stream(), duplex: "half",
    } as RequestInit), { kind: "unmatched" });
    await setImmediate();
    assert.deepEqual(cancelReasons, [reason, undefined]);

    const response = fetch(url, { method: "POST" });
    await replay.waitIdle();
    assert.equal(await (await response).text(), "empty body");
    replay.assertConsumed();
  });
});
