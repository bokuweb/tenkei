import { writeFileSync } from "node:fs";
import fc from "fast-check";
import { afterAll, beforeAll, test } from "vitest";
import { subjects } from "./subjects.mjs";

const local = process.env.ENGINE !== "tanstack";
const api = process.env.ENGINE === "baseline" ? await import("../../npm/dist/baseline/npm/oracle-core.js")
  : local ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const { date } = process.env.FIXED_ONLY === "1" ? subjects.fixed : subjects.old;
const id = process.env.ORACLE_PROPERTY;
const unit = id === "partial" ? "minutes" : "months";
const shape = process.env.REQUEST_SHAPE;
const mode = process.env.REQUEST_COPY;
const size = Number(process.env.REQUEST_COUNT);
const input = Array.from({ length: size }, (_, i) => {
  const amount = i % 3;
  if (shape === "numbers") return amount;
  const duration = { amount, unit };
  return shape === "records" ? duration : { duration };
});
const source = fc.constant(input);
const record = { calls: 0, checks: 0, converted: 0, modeled: 0 };
let begin;
beforeAll(() => { begin = performance.now(); });
afterAll(() => {
  record.suiteMs = performance.now() - begin;
  writeFileSync(process.env.REQUEST_LOG, JSON.stringify(record, (_, v) => Number.isNaN(v) ? "NaN" : v));
});

function read(row) {
  if (shape === "numbers") return { amount: row, unit };
  return shape === "records" ? row : row.duration;
}

api.oracleProperty({
  id,
  law: { statement: "Elapsed time equals the sum of all requests", authority: "Day.js", limits: String(size) },
  histories: {
    arbitrary: local ? api.fastCheckCampaign(p => fc.sample(source, p)) : source,
    runs: 1, fixedSeeds: [],
  },
  driver: (rows, publish) => {
    record.calls++;
    if (size === 3) record.input = structuredClone(rows);
    const pending = mode === "deep" ? structuredClone(rows) : mode === "slice" ? rows.slice() : rows;
    let total = 0;
    for (const row of pending) {
      const duration = read(row);
      const ms = duration.unit === "months" ? date.duration({ months: duration.amount }).asMilliseconds()
        : date(0).add(date.duration({ hours: 0, minutes: duration.amount })).valueOf();
      if (mode !== "readonly") {
        duration.amount = ms;
        duration.unit = "ms";
      }
      total += ms;
      record.converted++;
    }
    publish("elapsed", total);
  },
  model: rows => {
    if (size === 3) record.modelInput = structuredClone(rows);
    let expected = 0;
    for (const row of rows) {
      const { unit, amount } = read(row);
      expected += amount * (unit === "ms" ? 1 : unit === "months" ? 365 * 7200000 : 60000);
      record.modeled++;
    }
    return expected;
  },
  check: (_, trace, expected) => {
    record.checks++;
    record.actual = trace[0].value;
    record.expected = expected;
    return api.differs("elapsed", id, record.actual, expected) ?? api.pass;
  },
}, (title, body, timeout) => test(title, body, timeout));
