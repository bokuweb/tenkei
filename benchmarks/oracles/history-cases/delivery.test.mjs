import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { setImmediate as turn } from "node:timers/promises";
import fc from "fast-check";
import { afterAll, afterEach, onTestFinished } from "vitest";
import { cases } from "../delivery-cases.mjs";

const { ENGINE, VERSION, ORACLE_PROPERTY: id, DELIVERY_MODE: mode } = process.env;
const local = ENGINE === "tenkei";
const api = local ? await import(process.env.DELIVERY_PACKAGE) : await import("@tanstack/oracles");
const subject = cases.find(c => c.id === id);
const input = Object.freeze(structuredClone(subject.input));
const source = fc.constant(input);
const worker = id.startsWith("map-");
const budget = { runs: 1, operations: subject.operations, turns: 1, path: process.env.ORACLE_PATH, shrink: false };
const record = {
  seed: Number(process.env.ORACLE_SEED), input, predicate: id, budget,
  clock: worker ? "worker-setImmediate" : "node-setImmediate",
  calls: 0, checks: 0, executions: 0, events: [], published: [], seen: [], phases: [],
};
let phase = "driver";
let done;
afterEach(() => { phase = "afterEach"; });
afterAll(async () => {
  phase = "afterAll";
  await done;
  writeFileSync(process.env.RECORD, JSON.stringify(record));
});

api.oracleProperty({
  id,
  law: {
    statement: "No notification violates the release contract",
    authority: "p-queue, p-limit and Tokio regression histories",
    limits: "One fixed job sequence and one Node turn",
  },
  histories: {
    arbitrary: source,
    runs: budget.runs, fixedSeeds: [],
  },
  driver(plan, emit) {
    record.calls++;
    onTestFinished(() => { phase = "testFinished"; });
    assert.deepEqual(plan, input);
    const result = subject.run({
      input: plan, before: VERSION === "before",
      event(step) {
        record.events.push(step);
        if ("start" in step) record.executions++;
      },
      publish(checkpoint, value, ok) {
        record.phases.push(phase);
        record.published.push(structuredClone({ checkpoint, value, ok }));
        emit(checkpoint, value);
      },
    });
    done = (worker ? result.finished : Promise.all([result, turn()])).then(() => { record.events.push("end"); });
    if (mode === "joined") return done;
    if (worker) return result.ready.then(() => { phase = "afterDriver"; });
    phase = "afterDriver";
    return result;
  },
  ...(local && mode === "observe" ? { observeUntil: () => done } : {}),
  model: () => subject.expected,
  check(plan, trace, expected) {
    assert.deepEqual(plan, input);
    record.checks++;
    phase = "afterCheck";
    record.seen = trace.map(({ checkpoint, value }, i) => {
      assert.equal(checkpoint, expected[i][0]);
      return { checkpoint, value, ok: record.published[i].ok };
    });
    for (const [i, { checkpoint, value }] of trace.entries()) {
      const difference = api.differs(checkpoint, id, value, expected[i][1]);
      if (difference) {
        record.index = i;
        return difference;
      }
    }
    return api.pass;
  },
});
