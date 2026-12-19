import assert from "node:assert/strict";
import { test } from "vitest";
import fc from "fast-check";
import * as tanstack from "@tanstack/oracles";
import * as tenkei from "../../npm/laws.ts";

const values = fc.integer({ min: 0, max: 9999 });
const campaign = tenkei.fastCheckCampaign(params => fc.sample(values, params), values);
const valid = { name: "low", history: 0 };
const invalid = { name: "high", history: 10000 };
const identity = (h: number) => h;
const cases = [
  { name: "validFixed", seeds: [], build: identity, fixed: [valid, { name: "high", history: 9999 }] },
  { name: "invalidFixed", seeds: [], build: identity, fixed: [invalid], fixedOnly: true,
    error: /fixed history 0.*high.*canShrinkWithoutContext/ },
  { name: "fixedFirst", seeds: [], build: identity, fixed: [valid, invalid],
    error: /fixed history 1.*high.*canShrinkWithoutContext/ },
  { name: "default", seeds: [], build: identity },
  { name: "fixed", seeds: [42, 7], build: identity },
  { name: "invalid", seeds: [42], build: () => 10000, error: /second.*canShrinkWithoutContext/ },
  { name: "throws", seeds: [], build: () => { throw new Error("bad base"); }, error: /second.*bad base/ },
];

for (const runner of ["tanstack", "tenkei"]) {
  for (const { name, seeds, build, error, fixed, fixedOnly } of cases) {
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
    const histories = { fixedSeeds: seeds, runs: 1, fixed, constructed: fixedOnly ? [] : constructed };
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
      assert.deepEqual(registered, fixed && error ? [] : [seed, seed + 1].map(seed => fc.sample(values, { seed, numRuns: 1 })[0]));
    });
  }
}

tenkei.oracleProperty({
  id: "tenkei.callbackOnly",
  histories: {
    arbitrary: tenkei.fastCheckCampaign(params => fc.sample(values, params)),
    runs: 1, fixed: [invalid],
  },
  law: { statement: "A fixed job can lie outside the sampled range", authority: "queue", limits: "One job" },
  model: (h: number) => h,
  driver: (h, publish) => publish("job", h),
  check: (_, trace, expected) => tenkei.differs("job", "id", trace[0].value, expected) ?? tenkei.pass,
}, test);

for (const [name, states, measured, enters, error] of [
  ["missing", ["full"], [], [], /no constructed history enters full/],
  ["extra", ["full"], [], ["full", "empty"], /names undeclared states empty/],
  ["counted", ["full"], ["empty"], ["full", "empty"], /names undeclared states empty/],
] as const) {
  const id = "states." + name;
  const options = {
    id,
    law: { statement: "Track occupancy", authority: "queue", limits: "One job" },
    model: (h: number) => h,
    driver: (h: number, publish: (key: string, value: number) => void) => publish("job", h),
    check: () => ({ kind: "pass" } as const),
    reached: () => ["full"],
  };
  const histories = {
    runs: 1, fixedSeeds: [], states: [...states], measured: [...measured],
    constructed: [{ name: "insert", enters: [...enters], build: identity }],
  };
  for (const runner of ["tanstack", "tenkei"]) {
    let failure: unknown;
    try {
      if (runner === "tanstack") {
        tanstack.oracleProperty({ ...options, histories: { ...histories, arbitrary: values } });
      } else {
        tenkei.oracleProperty({ ...options, histories: { ...histories, arbitrary: campaign } }, test);
      }
    } catch (cause) {
      failure = cause;
    }
    test(runner + " " + id, () => assert.match(String(failure), error));
  }
}
