import { writeFileSync } from "node:fs";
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

for (const [name, scenario] of Object.entries(scenarios)) {
  const arbitrary = local ? api.fastCheckCampaign(params => {
    samples++;
    return fc.sample(scenario.inputs, params);
  }) : scenario.inputs;
  for (const [version, subject] of Object.entries(subjects)) {
    const id = version + "." + name;
    const records = checks[id] = [];
    api.oracleProperty({
      id,
      law: { statement: name, authority: "transfer.mjs", limits: "At most eight inputs" },
      histories: { arbitrary, runs: 32, fixedSeeds: [] },
      model: scenario.expected,
      driver: (history, publish) => {
        const value = observe({ run: target => scenario.observe(target, history) }, subject);
        records.push({ history, value });
        publish("value", value);
      },
      check: (_, trace, expected) => api.differs("value", id, trace[0].value, expected, name) ?? api.pass,
    }, (title, body, timeout) => test(title, body, timeout));
  }
}
