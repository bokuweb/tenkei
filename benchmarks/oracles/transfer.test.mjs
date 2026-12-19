import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { afterAll, beforeAll, test } from "vitest";
import fc from "fast-check";
import { observe, subjects } from "./subjects.mjs";
import { scenarios } from "./transfer.mjs";

const local = process.env.ENGINE === "tenkei";
const api = local ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const checks = {};
let samples = 0;
let start;
beforeAll(() => { start = performance.now(); });
afterAll(() => writeFileSync(process.env.TRANSFER_LOG, JSON.stringify({ checks, samples, suiteMs: performance.now() - start })));

function generator(name, scenario) {
  if (process.env.TRANSFER_INPUT) return fc.constant(JSON.parse(process.env.TRANSFER_INPUT));
  if (process.env.TRANSFER_CASE && process.env.ORACLE_PROPERTY === "old." + name) {
    return fc.constant(JSON.parse(readFileSync(process.env.TRANSFER_CASE, "utf8")).reduced);
  }
  if (process.env.TRANSFER_CHANGE === "single") {
    return scenario.inputs.map(keys => keys.length === 1 && keys[0] === false ? [true] : keys);
  }
  if (process.env.TRANSFER_CHANGE !== "1") return scenario.inputs;
  return name === "months"
    ? scenario.inputs.map(months => months.map(m => Math.max(0, m - 1)))
    : fc.array(fc.constantFrom("unused", null, false, 0, true), { maxLength: 8 });
}

for (const [name, scenario] of Object.entries(scenarios)) {
  const inputs = generator(name, scenario);
  const arbitrary = local ? api.fastCheckCampaign(params => {
    samples++;
    return fc.sample(inputs, params);
  }) : inputs;
  for (const [version, subject] of Object.entries(subjects)) {
    const id = version + "." + name;
    const records = checks[id] = [];
    api.oracleProperty({
      id,
      law: { statement: name, authority: "transfer.mjs", limits: "At most eight inputs" },
      histories: { arbitrary, runs: 32, fixedSeeds: [] },
      model: scenario.expected,
      driver: (history, publish) => {
        if (process.env.SIBLING_LOG) appendFileSync(process.env.SIBLING_LOG, JSON.stringify(history) + "\n");
        const value = observe({ run: target => scenario.observe(target, history) }, process.env.FIXED_ONLY === "1" ? subjects.fixed : subject);
        records.push({ history, value });
        publish("value", value);
      },
      check: (_, trace, expected) => api.differs("value", id, trace[0].value, expected, name) ?? api.pass,
    }, (title, body, timeout) => test(title, body, timeout));
  }
}
