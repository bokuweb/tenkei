import { queueCases as cases } from "../queue-cases.mjs";
import { observe, subjects } from "../subjects.mjs";
import { writeFileSync } from "node:fs";
import { afterAll, test } from "vitest";
import fc from "fast-check";

const local = process.env.ENGINE === "tenkei";
const api = local ? await import("../../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const subject = subjects[process.env.VERSION === "before" ? "old" : "fixed"];
const id = process.env.ORACLE_PROPERTY;
const mode = process.env.BATCH_MODE;
const source = fc.constant({ requests: [id] });
const record = { mode, calls: 0, checks: 0 };
afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record)));

api.oracleProperty({
  id,
  law: {
    statement: "Each queued request returns its specified result",
    authority: "Historical regression fixtures in subjects.mjs",
    limits: "One queued request per replay",
  },
  histories: {
    arbitrary: local ? api.fastCheckCampaign(params => fc.sample(source, params)) : source,
    runs: 1, fixedSeeds: [],
  },
  async driver(history, publish) {
    record.calls++;
    record.input = history.requests.slice();
    const batch = { ...history };
    const pending = mode === "shallow" ? batch.requests : batch.requests.slice();
    while (pending.length) {
      publish("result", await observe(cases[pending.shift()], subject));
    }
  },
  model: history => history.requests.map(key => cases[key].expected),
  check(_, trace, expected) {
    record.checks++;
    record.actual = trace.map(o => Number.isNaN(o.value) ? "NaN" : o.value);
    record.expected = expected;
    if (mode === "count") return api.differs("count", id, trace.length, expected.length) ?? api.pass;
    for (const [i, value] of expected.entries()) {
      const failure = api.differs("result", id, trace[i]?.value, value);
      if (failure) {
        record.index = i;
        return failure;
      }
    }
    return api.pass;
  },
}, (title, body, timeout) => test(title, body, timeout));
