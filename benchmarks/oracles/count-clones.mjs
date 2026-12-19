import assert from "node:assert/strict";
import fc from "fast-check";
import { subjects } from "./subjects.mjs";
import { scenarios } from "./transfer.mjs";

process.env.ORACLE_SEED = "0";
const api = process.argv[2] === "--baseline" ? await import("../../npm/dist/baseline/npm/oracle-core.js")
  : await import("../../npm/dist/npm/oracle-core.js");
let run;
let checks = 0;
api.oracleProperty({
  id: "stream",
  law: { statement: "Filter keys serialize", authority: "qs", limits: "Eight entries" },
  histories: {
    arbitrary: api.fastCheckCampaign(params => fc.sample(scenarios.filter.inputs, params)),
    runs: 16384, fixedSeeds: [],
  },
  model: () => "a=b",
  driver: async (history, publish) => publish("value", scenarios.filter.observe(subjects.fixed, history)),
  check: (_, trace, expected) => {
    checks++;
    return api.differs("value", "stream", trace[0].value, expected) ?? api.pass;
  },
}, (_, body) => { run = body; });

const clone = globalThis.structuredClone;
let calls = 0;
try {
  globalThis.structuredClone = (...args) => {
    calls++;
    return clone(...args);
  };
  await run();
} finally {
  globalThis.structuredClone = clone;
}
assert.equal(checks, 16385);
console.log({ checks, calls });
