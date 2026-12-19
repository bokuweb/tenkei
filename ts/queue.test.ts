import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";
import { createQueueSchedule } from "./queue.ts";

const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: await readFile(resolve(directory, "tenkei_bg.wasm")) });

test("the Wasm queue snapshots choices and releases FIFO across and within queues", async () => {
  const choices: number[] = JSON.parse("[1,1,100]");
  const schedule = createQueueSchedule(wasm, choices);
  choices.fill(0);
  const observed: string[] = [];
  const all = [
    "stock first", "billing first", "stock next", "shipment first", "billing next",
  ].map((label) => schedule.schedule(label, label).promise.then((value) => observed.push(value)));
  assert.deepEqual(await schedule.waitIdle(20), { released: 5, stop: "idle" });
  await Promise.all(all);
  assert.deepEqual(observed, [
    "billing first", "shipment first", "stock first", "stock next", "billing next",
  ]);
  assert.deepEqual(schedule.released(), observed);
  assert.equal(await schedule.waitOne(), false);
});

test("a rejected input promise is handled before it can be released to the consumer", async () => {
  const schedule = createQueueSchedule(wasm, [1]);
  const fault = new Error("write failed");
  const failed = schedule.schedule(Promise.reject(fault), "storage write");
  const working = schedule.schedule(Promise.resolve("found"), "audit read");
  assert.deepEqual(await schedule.waitIdle(0), { released: 0, stop: "turn_limit" });
  assert.equal(await schedule.waitOne(), true);
  assert.equal(await working.promise, "found");
  assert.deepEqual(schedule.released(), ["audit read"]);
  let failedSettled = false;
  const failure = failed.promise.catch((error: unknown) => {
    failedSettled = true;
    assert.equal(error, fault);
  });
  await Promise.resolve();
  assert.equal(failedSettled, false);
  assert.equal(await schedule.waitOne(), true);
  await failure;
  assert.equal(failedSettled, true);
});

test("cancellation drops pending gates and stops a released but still pending response", async () => {
  const schedule = createQueueSchedule(wasm, [1]);
  const beforeRelease = schedule.schedule(Promise.resolve("ignored"), "skip first");
  const beforeFailure = assert.rejects(beforeRelease.promise, { name: "AbortError" });
  assert.equal(beforeRelease.cancel(), true);
  assert.equal(beforeRelease.cancel(), false);
  await beforeFailure;

  const first = schedule.schedule("a", "stock first");
  let respond!: (value: string) => void;
  const producer = new Promise<string>((resolve) => { respond = resolve; });
  const afterRelease = schedule.schedule(producer, "billing first");
  const afterFailure = assert.rejects(afterRelease.promise, { name: "AbortError" });
  assert.equal(await schedule.waitOne(), true);
  assert.deepEqual(schedule.released(), ["billing first"]);
  assert.equal(afterRelease.cancel(), true);
  await afterFailure;
  respond("too late");
  assert.deepEqual(await schedule.waitIdle(10), { released: 1, stop: "idle" });
  assert.equal(await first.promise, "a");
  assert.equal(first.cancel(), false);
});

test("a replenishing queue stops at the explicit turn limit and can resume", async () => {
  const schedule = createQueueSchedule(wasm, []);
  function append(index: number): void {
    void schedule.schedule(index, `job ${index}`).promise.then(async (value) => {
      await Promise.resolve();
      if (value < 4) append(value + 1);
    });
  }
  append(1);
  const firstWait = schedule.waitIdle(3);
  await assert.rejects(schedule.waitOne(), /already in progress/);
  assert.deepEqual(await firstWait, { released: 3, stop: "turn_limit" });
  assert.deepEqual(schedule.released(), ["job 1", "job 2", "job 3"]);
  assert.deepEqual(await schedule.waitIdle(1), { released: 1, stop: "idle" });
  assert.deepEqual(schedule.released(), ["job 1", "job 2", "job 3", "job 4"]);
  await assert.rejects(schedule.waitIdle(Infinity), /nonnegative safe integer/);
});

test("non-integer, unsafe, sparse, and negative choices are rejected", () => {
  for (const choices of [[0.25], [-1], [NaN], [Infinity], [Number.MAX_SAFE_INTEGER + 1], new Array<number>(1)]) {
    assert.throws(() => createQueueSchedule(wasm, choices), /Queue choices must be nonnegative safe integers/);
  }
  assert.doesNotThrow(() => createQueueSchedule(wasm, [Number.MAX_SAFE_INTEGER]));
});

test("consumers may await a released rejection after draining the gates", async () => {
  const schedule = createQueueSchedule(wasm, []);
  const error = new Error("failed response");
  const held = schedule.schedule(Promise.reject(error), "request");
  assert.deepEqual(await schedule.waitIdle(1), { released: 1, stop: "idle" });
  await assert.rejects(held.promise, (actual) => actual === error);
});

test("waitOne selects a pending task before later arrivals can affect the choice", async () => {
  const queue = createQueueSchedule(wasm, [1]);
  const empty = queue.waitOne();
  const first = queue.schedule(1, "first");
  assert.equal(await empty, false);
  const next = queue.waitOne();
  const later = queue.schedule(2, "later");
  assert.equal(await next, true);
  assert.deepEqual(queue.released(), ["first"]);
  assert.equal(await first.promise, 1);
  await queue.waitIdle();
  assert.equal(await later.promise, 2);
});
