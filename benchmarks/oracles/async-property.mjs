import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import fc from "fast-check";
import { afterAll, test, vi } from "vitest";
import { beginClock } from "./async-clock.mjs";

const engine = process.env.ENGINE;
const local = engine === "tenkei";
const api = local ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");

export function registerAsync({ id, statement, authority, limits, run, judge }) {
  const input = Object.freeze(JSON.parse(process.env.ASYNC_INPUT).map(Object.freeze));
  const source = fc.constant(input);
  const budget = { runs: 1, operations: input.length, path: process.env.ORACLE_PATH, shrink: false };
  const published = [];
  const record = { engine, predicate: id, input, budget, calls: 0, checks: 0, executions: 0 };
  afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record)));

  api.oracleProperty({
    id,
    law: { statement, authority, limits },
    histories: {
      arbitrary: local ? api.fastCheckCampaign(params => fc.sample(source, params)) : source,
      runs: budget.runs, fixedSeeds: [],
    },
    async driver(history, publish) {
      record.calls++;
      assert.deepEqual(history, input);
      const clock = beginClock(vi);
      try {
        record.clock = vi.isFakeTimers() ? "vitest" : "none";
        record.schedule = await run(history, (checkpoint, value) => {
          published.push([checkpoint, structuredClone(value)]);
          return publish(checkpoint, value);
        }, clock);
        record.executions = record.schedule.events.filter(event => event.kind === "start").length;
        assert.equal(record.executions, input.length);
        assert.deepEqual(history, input);
      } finally {
        clock.release();
      }
    },
    model(history) {
      assert.deepEqual(history, input);
      return history.map(() => true);
    },
    check(history, trace, expected) {
      record.checks++;
      assert.deepEqual(history, input);
      assert.deepEqual(trace.map(o => [o.checkpoint, structuredClone(o.value)]), published);
      record.observations = trace.map(o => o.value);
      record.actual = judge(history, record.observations);
      record.expected = expected;
      assert.equal(record.actual.length, expected.length);
      const index = record.actual.findIndex((value, i) => value !== expected[i]);
      if (index === -1) return api.pass;
      record.index = index;
      return api.violation(trace[index].checkpoint, statement, id, { actual: record.actual[index], expected: expected[index] });
    },
  }, (title, body, timeout) => test(title, body, timeout));
}
