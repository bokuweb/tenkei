import assert from "node:assert/strict";
import fc from "fast-check";
import { afterEach, beforeEach } from "vitest";
import { oracleProperty, pass } from "tenkei/oracles/vitest";

const calls: number[] = [];
const controls = new Map([
  ['calibration: probe queue#full forced entered (state "full")', [0, 0]],
  ['calibration: probe queue#full forced not entered (state "full")', [2, 2]],
]);
beforeEach(() => { calls.length = 0; });
afterEach(({ task }) => {
  const registered = task.suite?.tasks.map(unit => unit.name).filter(name => name.startsWith("calibration: "));
  assert.deepEqual(registered, [...controls.keys()]);
  const expected = controls.get(task.name);
  if (expected) assert.deepEqual(calls, expected);
  if (task.name === "fixed history: partial") assert.deepEqual(calls, [1]);
  if (task.name === "random seed: generated") assert.equal(calls.length, 3);
});

oracleProperty({
  id: "vitest.queue",
  law: { statement: "Two items fill the queue", authority: "capacity", limits: "0 through 2" },
  histories: {
    arbitrary: fc.integer({ min: 0, max: 2 }), runs: 3,
    states: [{ name: "full", probe: "queue#full" }],
    fixed: [{ name: "partial", history: 1 }, { name: "empty", history: 0 }],
    constructed: [{ name: "capacity", enters: ["full"], build: () => 2 }],
  },
  probeHistories: { full: { notEntered: { fixed: "empty" } } },
  predict: size => ({ full: size === 2 }),
  model: size => size,
  async driver(size) {
    calls.push(size);
    await Promise.resolve();
    if (size) globalThis.__oracleProbe?.("queue#full", size === 2);
  },
  check: () => pass,
});
