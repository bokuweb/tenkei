import assert from "node:assert/strict";
import fc from "fast-check";
import { afterAll, test } from "vitest";
import { differs, oracleProperty, pass } from "tenkei/oracles/vitest";

const observed = new Set<number>();
const input = fc.integer({ min: 0, max: 100 });
const law = { statement: "Doubled values match", authority: "integer arithmetic", limits: "0 through 100" };

oracleProperty({
  id: "vitest.double",
  law,
  histories: {
    arbitrary: input, runs: 3, fixedSeeds: [7],
    fixed: [{ name: "endpoint", history: 0 }],
    constructed: [{ name: "endpoint", enters: [], build: () => 100 }],
  },
  model: n => n * 2,
  driver(n, observe) {
    observed.add(n);
    observe("double", n + n);
  },
  check: (_, trace, expected) => differs("double", "vitest.double", trace[0].value, expected) ?? pass,
});

afterAll(() => {
  for (const value of [0, 100, ...fc.sample(input, { seed: 7, numRuns: 3 })]) {
    assert.ok(observed.has(value), "missing input " + value);
  }
});

const item = { name: "first", enters: [], build: (n: number) => n };
const fixed = { name: "first", history: 1 };
for (const [id, histories, error] of [
  ["reserved", { constructed: [{ ...item, name: "generated" }] }, /constructed history "generated"/],
  ["duplicateConstructed", { constructed: [item, item] }, /two constructed histories/],
  ["duplicateFixed", { fixed: [fixed, fixed] }, /two fixed histories/],
] as const) {
  test(id, () => {
    assert.throws(() => oracleProperty({
      id, law, histories: { arbitrary: input, runs: 1, ...histories },
      model: n => n, driver() {}, check: () => pass,
    }), error);
  });
}

for (const [id, options, error] of [
  ["emptyOwnership", { owns: [], predict: () => ({}) }, /owns/],
  ["invalidWork", { work: { ratio: NaN } }, /work\.ratio/],
  ["enumeratedPrediction", { predict: () => ({}) }, /predict/],
] as const) {
  test(id, () => {
    assert.throws(() => oracleProperty({
      id, law, histories: [1], ...options,
      model: n => n, driver() {}, check: () => pass,
    }), error);
  });
}
