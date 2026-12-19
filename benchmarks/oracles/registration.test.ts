import assert from "node:assert/strict";
import { test } from "vitest";
import fc from "fast-check";
import * as tanstack from "@tanstack/oracles";
import * as tenkei from "../../npm/laws.ts";

const values = fc.integer({ min: 0, max: 9999 });
const campaign = tenkei.fastCheckCampaign(params => fc.sample(values, params), values);
const cases = [
  { name: "default", seeds: [], build: (h: number) => h },
  { name: "fixed", seeds: [42, 7], build: (h: number) => h },
  { name: "invalid", seeds: [42], build: () => 10000, error: /second.*canShrinkWithoutContext/ },
  { name: "throws", seeds: [], build: () => { throw new Error("bad base"); }, error: /second.*bad base/ },
];

for (const runner of ["tanstack", "tenkei"]) {
  for (const { name, seeds, build, error } of cases) {
    const seen: number[] = [];
    const constructed = ["first", "second"].map((label, index) => ({
      name: label, enters: [], build: (h: number) => {
        seen.push(h);
        return index === 0 ? h : build(h);
      },
    }));
    const property = {
      id: runner + "." + name,
      law: { statement: "A job preserves its id", authority: "queue", limits: "One job" },
      model: (h: number) => h,
      driver: (h: number, publish: (key: string, value: number) => void) => publish("job", h),
      check: () => ({ kind: "pass" } as const),
    };
    const histories = { fixedSeeds: seeds, runs: 1, constructed };
    let failure: unknown;
    try {
      if (runner === "tanstack") {
        tanstack.oracleProperty({ ...property, histories: { ...histories, arbitrary: values } });
      } else {
        tenkei.oracleProperty({ ...property, histories: { ...histories, arbitrary: campaign } }, test);
      }
    } catch (cause) {
      failure = cause;
    }
    const registered = seen.slice();
    test(property.id + " registration", () => {
      if (error) assert.match(String(failure), error);
      else assert.equal(failure, undefined);
      const seed = seeds[0] ?? 0;
      assert.deepEqual(registered, [seed, seed + 1].map(seed => fc.sample(values, { seed, numRuns: 1 })[0]));
    });
  }
}
