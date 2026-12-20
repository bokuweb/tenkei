import assert from "node:assert/strict";
import test from "node:test";
import fc from "fast-check";
import { fastCheckCampaign } from "../../npm/oracle-core.ts";
import { examples } from "../../npm/law-histories.ts";

test("generated failures use fast-check's seed while fixed declarations and explicit replay keep their seed", () => {
  const values = fc.integer();
  const arbitrary = fastCheckCampaign(params => fc.sample(values, params));
  for (const seed of [-4294967299, -2147483648, 0, 2147483647, 4294967299]) {
    const plan = { arbitrary, runs: 1, fixedSeeds: [seed] };
    const ref = fc.check(fc.property(values, () => false), { seed, numRuns: 1, endOnFailure: true });
    const [fixed, generated] = examples(plan, { kind: "broad", seed }, seed);
    const [replayed] = examples(plan, {
      kind: "replay", seed, property: "limit", path: "0", unit: "random seed: generated",
    }, seed);
    assert.deepEqual([fixed.seed, generated.seed, replayed.seed], [seed, ref.seed, seed]);
    for (const sample of [fixed, generated, replayed]) assert.deepEqual([sample.history], ref.counterexample);
  }
});
