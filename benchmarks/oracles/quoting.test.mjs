import { test } from "vitest";
import fc from "fast-check";

const tenkei = process.env.ENGINE === "tenkei";
const api = tenkei ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const values = fc.integer({ min: 0, max: 9999 });
const arbitrary = tenkei ? api.fastCheckCampaign(params => fc.sample(values, params), values) : values;

for (const [key, name] of Object.entries({ space: "two words", apostrophe: "author's batch", dollar: "cost $PRICE" })) {
  api.oracleProperty({
    id: "quote." + key,
    law: { statement: "The stored value survives", authority: "counter", limits: "One counter" },
    histories: {
      arbitrary, runs: 1, fixedSeeds: [], bases: 1,
      constructed: [{ name, enters: [], build: () => 7777 }],
    },
    model: value => value,
    driver: (value, publish) => publish("stored", value === 7777 ? 0 : value),
    check: (_, trace, expected) => api.differs("stored", "counter", trace[0].value, expected) ?? api.pass,
  }, (name, body, timeout) => test(name, body, timeout));
}
