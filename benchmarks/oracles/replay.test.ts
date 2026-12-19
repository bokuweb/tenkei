import assert from "node:assert/strict";
import test from "node:test";
import fc from "fast-check";
import { fastCheckReplay, oracleProperty, OracleViolation, setOracleTest, pass, differs } from "../../npm/oracles.ts";

test("Tenkei replays a fast-check counterexample at its original seed and shrink path", async () => {
  const orders = fc.array(fc.integer({ min: 0, max: 50 }), { maxLength: 8 });
  const total = (xs: readonly number[]) => xs.reduce((a, b) => a + b, 0);
  const failure = await fc.check(fc.asyncProperty(orders, async xs => total(xs) < 85), { seed: 1, numRuns: 100 });
  assert.deepEqual(failure.counterexample, [[35, 50]]);
  assert.equal(failure.counterexamplePath, "1:1:3");
  const id = "order.limit";
  Object.assign(process.env, {
    ORACLE_SEED: String(failure.seed),
    ORACLE_PATH: failure.counterexamplePath,
    ORACLE_UNIT: "random seed: generated",
    ORACLE_PROPERTY: id,
  });
  const cases: (() => Promise<void>)[] = [];
  setOracleTest((_, body) => cases.push(body));
  const seen: number[][] = [];
  oracleProperty({
    id,
    law: { statement: "The total stays below 85", authority: "Order limit", limits: "Eight orders" },
    histories: { runs: 100, arbitrary: fastCheckReplay(params => fc.sample(orders, params)) },
    model: () => true,
    driver: (xs, observe) => {
      seen.push([...xs]);
      observe("limit", total(xs) < 85);
    },
    check: (_, trace, expected) => differs("limit", id, trace[0].value, expected) ?? pass,
  });
  assert.equal(cases.length, 1);
  await assert.rejects(cases[0], OracleViolation);
  assert.deepEqual(seen, failure.counterexample);
});

test("a missing shrink candidate or unsupported unit cannot pass as a replay", async () => {
  const { examples } = await import("../../npm/law-histories.ts");
  const arbitrary = fastCheckReplay(params => fc.sample(fc.constant(0), params));
  const source = { runs: 1, arbitrary };
  const selection = { kind: "replay", seed: 1, path: "0:0", property: "order.limit", unit: "random seed: generated" } as const;
  assert.throws(() => [...examples(source, selection, 1)], /select one fast-check history/);
  assert.throws(() => [...examples(source, { ...selection, unit: "random seed: insert" }, 1)], /requires a replay/);
  assert.throws(() => [...examples(source, { kind: "broad", seed: 1 }, 1)], /requires a replay/);
});
