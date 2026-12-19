import { writeFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import fc from "fast-check";
import limitA from "limitA";
import limitB from "limitB";
import { afterAll, beforeAll, test } from "vitest";
import { commands, faults, model, observe, runs } from "./admission.mjs";

const tenkei = process.env.ENGINE === "tenkei";
const api = tenkei ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const sampling = { calls: 0, ms: 0 };
const arbitrary = tenkei ? api.fastCheckCampaign(params => {
  const started = performance.now();
  const values = fc.sample(commands, params);
  if (params.path?.includes(":")) {
    sampling.calls++;
    sampling.ms += performance.now() - started;
  }
  return values;
}) : commands;
const records = {};
let start;
beforeAll(() => { start = performance.now(); });
afterAll(() => {
  const ms = performance.now() - start;
  writeFileSync(".generated/admission.json", JSON.stringify({ records, ms, sampling }));
});

for (const [name, create] of Object.entries({ limitA, limitB })) {
  for (const fault of process.env.FIXED_ONLY === "1" ? ["clean"] : ["clean", ...faults]) {
    const id = name + "." + fault;
    const seen = records[id] = [];
    api.oracleProperty({
      id, timeout: 5000,
      law: {
        statement: "The limiter admits waiting jobs in order up to its current capacity",
        authority: "p-limit public API and FIFO assumption",
        limits: "Up to sixteen operations, with a turn between consecutive operations",
      },
      histories: { arbitrary, runs, fixedSeeds: [] },
      model,
      driver: async (history, publish) => publish("jobs", await observe(create, fault, history)),
      check: (history, trace, expected) => {
        const actual = trace[0].value;
        const index = expected.findIndex((step, i) => !isDeepStrictEqual(step, actual[i]));
        const mismatch = index < 0 ? null : { index, expected: expected[index], actual: actual[index] };
        seen.push({ history, mismatch });
        return mismatch ? api.differs("jobs", id, actual[index], expected[index], "ADMISSION") : api.pass;
      },
    }, (name, body, timeout) => test(name, body, timeout));
  }
}
