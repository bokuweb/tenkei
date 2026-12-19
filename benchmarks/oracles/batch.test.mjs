import { writeFileSync } from "node:fs";
import fc from "fast-check";
import { afterAll, beforeAll, test } from "vitest";
import { scenarios } from "./transfer.mjs";
import { observe, subjects } from "./subjects.mjs";
import { queuePeak } from "./queue-peak.mjs";

const local = process.env.ENGINE !== "tanstack";
const start = performance.now();
const api = process.env.ENGINE === "baseline" ? await import("../../npm/dist/baseline/npm/oracle-core.js")
  : local ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const importMs = performance.now() - start;
const jobs = fc.array(fc.integer({ min: 0, max: 4 }), { minLength: 1, maxLength: 8 });
const results = {};
let begin;
beforeAll(() => { begin = performance.now(); });
afterAll(() => writeFileSync(process.env.BATCH_LOG, JSON.stringify({ importMs, suiteMs: performance.now() - begin, results })));

function register(id, target, filter, source, runs) {
  const arbitrary = local ? api.fastCheckCampaign(params => fc.sample(source, params)) : source;
  const { effects, values } = results[id] = { effects: [], values: [] };
  api.oracleProperty({
    id,
    law: { statement: filter ? "Filter keys serialize" : "Queue stays serial", authority: id, limits: "Eight entries" },
    histories: { arbitrary, runs, fixedSeeds: [] },
    model: () => filter ? "a=b" : 1,
    driver: async (history, publish) => {
      effects.push(history);
      const value = filter
        ? observe({ run: t => scenarios.filter.observe(t, history) }, target)
        : await queuePeak(target.Queue, history, 4);
      publish("value", value);
    },
    check: (_, trace, expected) => {
      values.push(trace[0].value);
      return api.differs("value", id, trace[0].value, expected, "REGRESSION") ?? api.pass;
    },
  }, (title, body, timeout) => test(title, body, timeout));
}

if (process.env.FIXED_ONLY === "1") {
  register("stream", subjects.fixed, true, scenarios.filter.inputs, 16384);
} else {
  for (let seed = 1; seed <= 20; seed++) {
    for (const [name, inputs] of [["qs", scenarios.filter.inputs], ["queue", jobs]]) {
      const [history] = fc.sample(inputs, { seed, numRuns: 1 });
      for (const [version, target] of Object.entries(subjects)) {
        register(name + "." + seed + "." + version, target, name === "qs", fc.constant(history), 1);
      }
    }
  }
}
