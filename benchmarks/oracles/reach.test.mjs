import { test } from "vitest";
import fc from "fast-check";

const tenkei = process.env.ENGINE === "tenkei";
const api = tenkei ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const values = fc.array(fc.integer(), { maxLength: 3 });
const arbitrary = tenkei ? api.fastCheckCampaign(params => fc.sample(values, params), values) : values;

const cases = [
  { name: "empty", build: () => [] },
  { name: "populated", build: () => [1] },
  { name: "drawn", fixedSeeds: [7], drawnBases: 1, build: batch => batch.length === 2 ? [] : [1] },
  { name: "fixed", fixedSeeds: [7], build: batch => batch.length === 3 ? [] : [1] },
  ...[[], [1]].map(history => ({
    name: history.length ? "savedPresent" : "savedMissing",
    build: () => [1],
    fixed: [
      { name: "control", history: [1] },
      { name: "target", history, enters: ["nonempty"] },
    ],
  })),
];

for (const { name, fixedSeeds = [], drawnBases = 0, fixed, build } of cases) {
  api.oracleProperty({
    id: "reach." + name,
    law: { statement: "A batch preserves its length", authority: "batch", limits: "Three items" },
    histories: {
      arbitrary, runs: 1, fixed, fixedSeeds, bases: 1, drawnBases, states: ["nonempty"],
      constructed: [{ name: "insert", enters: ["nonempty"], build }],
    },
    model: batch => batch.length,
    driver: (batch, publish) => publish("size", batch.length),
    check: (_, trace, expected) => api.differs("size", "count", trace[0].value, expected) ?? api.pass,
    reached: (_, trace) => trace[0].value > 0 ? ["nonempty"] : [],
  }, (name, body, timeout) => test(name, body, timeout));
}
