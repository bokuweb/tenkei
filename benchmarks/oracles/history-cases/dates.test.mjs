import { writeFileSync } from "node:fs";
import { afterAll, test } from "vitest";
import fc from "fast-check";

const local = process.env.ENGINE === "tenkei";
const api = local ? await import("../../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const dates = process.env.VERSION === "before" ? await import("before") : await import("after");
const id = process.env.ORACLE_PROPERTY;
const mode = process.env.DATE_MODE;
const hours = id === "hours";
const source = fc.constant({ requests: hours ? [60, -61] : [20, 9] });
const record = { mode, calls: 0, checks: 0 };
afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record)));

api.oracleProperty({
  id,
  law: {
    statement: hours ? "Discard incomplete hours toward zero" : "A 1ms intersection counts as one day",
    authority: "date-fns 3.3.0 release notes",
    limits: "Two requests per replay",
  },
  histories: {
    arbitrary: local ? api.fastCheckCampaign(params => fc.sample(source, params)) : source,
    runs: 1, fixedSeeds: [],
  },
  driver(history, publish) {
    record.calls++;
    record.input = history.requests.slice();
    const batch = { ...history };
    const pending = mode === "shallow" ? batch.requests : batch.requests.slice();
    while (pending.length) {
      const n = pending.shift();
      publish("result", hours ? dates.minutesToHours(n) : dates.getOverlappingDaysInIntervals(
        { start: n, end: n + 2 }, { start: n + 1, end: n + 3 },
      ));
    }
  },
  model: history => history.requests.map(n => hours ? Math.trunc(n / 60) : 1),
  check(_, trace, expected) {
    record.checks++;
    record.actual = trace.map(o => o.value);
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
