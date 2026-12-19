import { writeFileSync } from "node:fs";
import { afterAll, test } from "vitest";
import fc from "fast-check";
import { subjects } from "./subjects.mjs";

const local = process.env.ENGINE !== "tanstack";
const api = process.env.ENGINE === "baseline" ? await import("../../npm/dist/baseline/npm/oracle-core.js")
  : local ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const { date } = process.env.FIXED_ONLY === "1" ? subjects.fixed : subjects.old;
const mode = process.env.HISTORY_MODE;
const months = process.env.ORACLE_PROPERTY === "months";
const source = fc.constant([0, 1, 2]);
const record = { calls: 0, checks: 0 };
afterAll(() => writeFileSync(process.env.HISTORY_LOG, JSON.stringify(record)));

api.oracleProperty({
  id: process.env.ORACLE_PROPERTY,
  law: { statement: "Each duration converts to the expected milliseconds", authority: "Day.js", limits: "Three requests" },
  histories: {
    arbitrary: local ? api.fastCheckCampaign(params => fc.sample(source, params)) : source,
    runs: 1, fixedSeeds: [],
  },
  ...(mode === "resolve" && { resolve: history => history.slice() }),
  driver: (history, publish) => {
    record.calls++;
    record.input = history.slice();
    const pending = mode === "copy" ? history.slice() : history;
    while (pending.length) {
      const n = pending.shift();
      publish("elapsed", months ? date.duration({ months: n }).asMilliseconds()
        : date(0).add(date.duration({ hours: 0, minutes: n })).valueOf());
    }
  },
  model: history => history.map(n => n * (months ? 365 * 7200000 : 60000)),
  check: (_, trace, expected) => {
    record.checks++;
    record.expected = expected;
    record.actual = trace.map(o => Number.isNaN(o.value) ? "NaN" : o.value);
    if (mode === "length") {
      const count = api.differs("count", "batch", trace.length, expected.length);
      if (count) {
        record.failure = "count";
        return count;
      }
    }
    for (const [i, ms] of expected.entries()) {
      const failure = api.differs("elapsed", "batch", trace[i]?.value, ms);
      if (failure) {
        record.failure = "elapsed";
        return failure;
      }
    }
    return api.pass;
  },
}, (title, body, timeout) => test(title, body, timeout));
