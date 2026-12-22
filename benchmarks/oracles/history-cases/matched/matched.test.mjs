import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import fc from "fast-check";
import { afterAll, test, vi } from "vitest";
import { histories, operations, rules } from "./cases.mjs";

const local = process.env.ENGINE === "tenkei";
const api = local ? await import("../../../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const { default: semver } = process.env.VERSION === "before" ? await import("semver-old") : await import("semver-fixed");
const id = process.env.ORACLE_PROPERTY;
const rule = rules[id];
const source = histories(rule);
const budget = { runs: 1, operations, path: process.env.ORACLE_PATH, shrink: false };
const record = { engine: process.env.ENGINE, predicate: id, budget, calls: 0, checks: 0, executions: 0 };
afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record)));

api.oracleProperty({
  id,
  law: {
    statement: rule.statement,
    authority: "npm/node-semver #" + rule.pr,
    limits: "Eight draws with replacement from eight boundary cases",
  },
  histories: {
    arbitrary: local ? api.fastCheckCampaign(params => fc.sample(source, params)) : source,
    runs: budget.runs, fixedSeeds: [],
  },
  driver(input, publish) {
    record.calls++;
    record.clock = vi.isFakeTimers() ? "vitest" : "none";
    record.input = Object.freeze(input.slice());
    for (const value of input) {
      const result = rule.evaluate(semver, value);
      record.executions++;
      publish("result", result);
    }
  },
  model(input) {
    return input.map(value => rule.expected[value]);
  },
  check(input, trace, expected) {
    record.checks++;
    assert.deepEqual(input, record.input);
    record.actual = trace.map(o => o.value);
    record.expected = expected;
    const index = record.actual.findIndex((value, i) => value !== expected[i]);
    if (index === -1) return api.pass;
    record.index = index;
    return api.violation("result", rule.statement, id, { actual: record.actual[index], expected: expected[index] });
  },
}, (title, body, timeout) => test(title, body, timeout));
