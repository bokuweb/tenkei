import { test } from "vitest";
import fc from "fast-check";

const tenkei = process.env.ENGINE === "tenkei";
const api = tenkei ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const values = fc.array(fc.integer(), { maxLength: 3 });
const arbitrary = tenkei ? api.fastCheckCampaign(params => fc.sample(values, params), values) : values;

for (const name of ["empty", "populated"]) {
  api.oracleProperty({
    id: "reach." + name,
    law: { statement: "A batch preserves its length", authority: "batch", limits: "Three items" },
    histories: {
      arbitrary, runs: 1, fixedSeeds: [], bases: 1, states: ["nonempty"],
      constructed: [{ name: "insert", enters: ["nonempty"], build: () => name === "empty" ? [] : [1] }],
    },
    model: batch => batch.length,
    driver: (batch, publish) => publish("size", batch.length),
    check: (_, trace, expected) => api.differs("size", "count", trace[0].value, expected) ?? api.pass,
    reached: (_, trace) => trace[0].value > 0 ? ["nonempty"] : [],
  }, (name, body, timeout) => test(name, body, timeout));
}
