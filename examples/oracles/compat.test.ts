import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { differs, forwardCut, readOracleRunConfig, scheduleFrom, useOracleClock } from "@tanstack/oracles";
import { expect, test, vi } from "vitest";

import { traceVerdict } from "../../ts/oracles.ts";
import { forwardCut as tenkeiCut } from "../../ts/campaign.ts";
import { withOracleClock } from "../../ts/clock.ts";
import { readOracleConfig } from "../../ts/config.ts";
import { encodeOracleComparison } from "../../ts/data.ts";
import { createQueueSchedule } from "../../ts/queue.ts";

const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });

test("TanStack differs and Wasm agree on supported values", () => {
  const values = [
    null, undefined, 0, -0, NaN, Infinity, false, 1, 1n, "1", {}, { x: undefined },
    [2, 1], [1, 2], { a: 1, b: 2 }, { b: 2, a: 1 },
    new Set([1n, 2n]), new Set([2n, 1n]),
    new Map([[1, "a"], [2, "b"]]), new Map([[2, "b"], [1, "a"]]),
    new Error("closed", { cause: -0 }), new Error("closed", { cause: 0 }),
  ];
  for (const expected of values) {
    for (const actual of values) {
      const mismatch = JSON.parse(wasm.compareObservations(JSON.stringify({
        law: "same_data",
        expected: [encodeOracleComparison(expected)],
        actual: [encodeOracleComparison(actual)],
      })));
      expect(mismatch === null).toBe(differs("view", "same_data", actual, expected) === undefined);
    }
  }
});

test("forward cuts skip intermediate publications and never move backward", () => {
  const cuts = [0, 1, 2, 1, 3];
  for (let index = 0; index <= cuts.length; index++) {
    for (const value of [0, 1, 2, 3, 4]) {
      const upstream = forwardCut(cuts, value, index, Object.is);
      expect(tenkeiCut(wasm, cuts, value, index) ?? -1).toBe(upstream);
    }
  }
});

test("replay configuration agrees on path, property, unit and multiplier", () => {
  const env = {
    ORACLE_SEED: "-3", ORACLE_PROPERTY: "todo.remove_target", ORACLE_PATH: "0:2:1",
    ORACLE_UNIT: "random seed: generated", ORACLE_RUNS_MULTIPLIER: "3",
  };
  const upstream = readOracleRunConfig(env);
  expect(readOracleConfig(wasm, env)).toMatchObject({
    selection: {
      kind: "replay", seed: upstream.campaignSeed, path: upstream.replayPath,
      property: upstream.replayProperty, unit: upstream.replayUnit,
    },
    multiplier: upstream.multiplier,
  });
  for (const invalid of [{ ORACLE_PATH: "1" }, { ORACLE_RUNS_MULTIPLIER: "0" }]) {
    expect(() => readOracleRunConfig(invalid)).toThrow();
    expect(() => readOracleConfig(wasm, invalid)).toThrow();
  }
});

test("queue choices preserve FIFO and reproduce cross-client release order", async () => {
  for (const choices of [[], [1], [1, 1, 2], [8, 7, 6, 5]]) {
    const upstream = scheduleFrom(choices);
    const tenkei = createQueueSchedule(wasm, choices);
    const first: string[] = [];
    const second: string[] = [];
    const labels = ["a write", "b write", "a commit", "c read", "b commit"];
    const completions = labels.flatMap(label => [
      upstream.schedule(label, label).then(value => first.push(value)),
      tenkei.schedule(label, label).promise.then(value => second.push(value)),
    ]);
    await upstream.waitIdle();
    expect(await tenkei.waitIdle()).toEqual({ released: labels.length, stop: "idle" });
    await Promise.all(completions);
    expect(tenkei.released()).toEqual(upstream.released());
    expect(second).toEqual(first);
  }
});

test("virtual timers restore the real clock and keep microtasks between deadlines", async () => {
  const realDate = Date;
  const history = async () => {
    const start = Date.now();
    const events: (number | string)[] = [];
    const timer = setTimeout(() => events.push("cancelled"), 2);
    clearTimeout(timer);
    setTimeout(() => {
      events.push(Date.now() - start);
      queueMicrotask(() => events.push("microtask"));
    }, 5);
    await new Promise<void>(resolve => setTimeout(resolve, 12));
    events.push(Date.now() - start);
    return events;
  };
  const clock = useOracleClock({ maxTimers: 2 });
  let expected;
  try {
    const pending = history();
    await vi.advanceTimersByTimeAsync(12);
    expected = await pending;
  } finally {
    clock.release();
  }
  expect(expected).toEqual([5, "microtask", 12]);
  expect(await withOracleClock(history, { maxTimers: 2 })).toEqual(expected);
  expect(Date).toBe(realDate);
});

test("trace verdicts keep the identity of missing or reordered checkpoints", () => {
  const row = { checkpoint: "0", value: { title: "first" } };
  const expected = [row.value, row.value];
  expect(traceVerdict(wasm, "steps", expected, [row, row])).toMatchObject({
    kind: "violation", law: "steps", checkpoint: "1", difference: "checkpoint",
  });
  expect(traceVerdict(wasm, "steps", expected, [row])).toMatchObject({
    kind: "violation", checkpoint: "1", difference: "observation",
  });
  expect(traceVerdict(wasm, "steps", [null], [{ ...row, value: undefined }])).toMatchObject({
    kind: "violation", checkpoint: "0", difference: "missing observation",
  });
});
