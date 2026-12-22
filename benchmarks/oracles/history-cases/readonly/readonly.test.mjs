import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { afterAll, test } from "vitest";
import fc from "fast-check";
import { draws, rules } from "./cases.mjs";

const local = process.env.ENGINE === "tenkei";
const api = local ? await import("../../../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const id = process.env.ORACLE_PROPERTY;
const rule = rules(process.env.VERSION)[id];
const source = draws(id);
const record = { calls: 0, checks: 0 };
afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record)));

api.oracleProperty({
  id,
  law: {
    statement: rule.statement,
    authority: id === "entity" ? "qs 6.13.1 parse test" : "Day.js 1.11.10 changelog",
    limits: "32 inputs per seed",
  },
  histories: {
    arbitrary: local ? api.fastCheckCampaign(params => fc.sample(source, params)) : source,
    runs: 1, fixedSeeds: [],
  },
  driver(input, publish) {
    record.calls++;
    record.input = input.slice();
    for (const n of input) publish("result", rule.actual(n));
  },
  model: input => input.map(rule.expected),
  check(input, trace, expected) {
    record.checks++;
    assert.deepEqual(input, record.input);
    assert.equal(trace.length, input.length);
    record.actual = trace.map(o => o.value);
    record.expected = expected;
    for (const [i, value] of expected.entries()) {
      const failure = api.differs("result", id, record.actual[i], value);
      if (failure) {
        record.index = i;
        return failure;
      }
    }
    return api.pass;
  },
}, (title, body, timeout) => test(title, body, timeout));
