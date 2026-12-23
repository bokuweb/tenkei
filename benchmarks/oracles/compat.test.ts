import { expect, test } from "vitest";
import * as upstream from "oracles9";
import * as compat from "../../npm/dist/npm/compat.js";
import * as direct from "../../npm/dist/npm/vitest.js";

test("shared imports expose exactly the upstream values and reuse the Vitest implementation", () => {
  expect(Object.keys(compat).sort()).toEqual(Object.keys(upstream).sort());
  for (const [name, value] of Object.entries(compat)) {
    if (name !== "oracleProperty") expect(value, name).toBe(Reflect.get(direct, name));
  }
  for (const { oracleProperty } of [upstream, compat]) {
    // @ts-expect-error owns is required in 0.0.9.
    expect(() => oracleProperty({ id: "none", law: { statement: "s", authority: "a", limits: "l" },
      histories: [1], model: () => 1, driver() {}, check: () => upstream.pass })).toThrow("none: `owns` must be a non-empty literal list of strings");
  }
  expect(upstream.oracleRouteOf(compat.oracleFixedSeed(42))).toBe("fixed seed");
  expect(compat.oracleRouteOf(upstream.oracleFixedSeed(42))).toBe("fixed seed");
});
