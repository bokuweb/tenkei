import { expect, test } from "vitest";

const { scheduleFrom } = process.env.ENGINE === "tenkei"
  ? await import("../../npm/dist/npm/oracles.js")
  : await import("@tanstack/oracles");

test("an empty waitOne leaves later arrivals pending", async () => {
  const queue = scheduleFrom([]);
  const waiting = queue.waitOne();
  queue.schedule(1, "later");
  await waiting;
  expect(queue.released()).toEqual([]);
  await queue.waitIdle();
  expect(queue.released()).toEqual(["later"]);
});

test("a choice counts queues present at the call", async () => {
  const queue = scheduleFrom([1]);
  queue.schedule(1, "first");
  const waiting = queue.waitOne();
  queue.schedule(2, "later");
  await waiting;
  expect(queue.released()).toEqual(["first"]);
  await queue.waitIdle();
  expect(queue.released()).toEqual(["first", "later"]);
});

test("waitIdle still collects queued microtasks and continuations", async () => {
  const queue = scheduleFrom([]);
  queueMicrotask(() => queue.schedule(1, "first").then(() => queue.schedule(2, "next")));
  await queue.waitIdle();
  expect(queue.released()).toEqual(["first", "next"]);
});
