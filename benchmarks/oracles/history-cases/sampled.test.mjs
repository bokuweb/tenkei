import { writeFileSync } from "node:fs";
import { afterAll, test } from "vitest";
import fc from "fast-check";

const local = process.env.ENGINE === "tenkei";
const api = local ? await import("../../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const before = process.env.VERSION === "before";
const dates = before ? await import("before") : await import("after");
const { fr, cs } = before ? await import("before/locale") : await import("after/locale");
const id = process.env.ORACLE_PROPERTY;
const cases = {
  french: {
    statement: "Use the ordinal only on the first day of January",
    actual: day => dates.format(new Date(2024, 0, day), "do MMMM", { locale: fr }),
    expected: day => day === 1 ? "1er janvier" : day + " janvier",
  },
  czech: {
    statement: "Include the minute count even in the singular",
    actual: minutes => dates.formatDistance(0, minutes * 60000, { locale: cs }),
    expected: n => n + (n === 1 ? " minuta" : n < 5 ? " minuty" : " minut"),
  },
  seconds: {
    statement: "Return whole seconds with positive zero for subsecond differences",
    actual: ms => dates.differenceInSeconds(ms, 0),
    expected: ms => Math.trunc(ms / 1000) || 0,
  },
};
const rule = cases[id];
const bounds = id === "seconds" ? { min: -15000, max: 15000 } : { min: 1, max: 31 };
const draws = fc.array(fc.integer(bounds), { minLength: 32, maxLength: 32 });
const source = process.env.DRAW_MODE === "boundary"
  ? draws.map(input => [bounds.min, bounds.max, ...input.slice(2)])
  : draws;
const record = { calls: 0, checks: 0 };
afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record,
  (_, value) => Object.is(value, -0) ? "-0" : value)));

api.oracleProperty({
  id,
  law: { statement: rule.statement, authority: "date-fns v3.3.0", limits: JSON.stringify(bounds) },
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
  check(_, trace, expected) {
    record.checks++;
    record.actual = trace.map(o => o.value);
    record.expected = expected;
    for (const [i, value] of expected.entries()) {
      const failure = api.differs("result", id, trace[i].value, value);
      if (failure) {
        record.index = i;
        return failure;
      }
    }
    return api.pass;
  },
}, (title, body, timeout) => test(title, body, timeout));
