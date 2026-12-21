import { expect, test } from "vitest";
import * as upstream from "@tanstack/oracles";
import * as compat from "../../npm/dist/npm/compat.js";
import * as direct from "../../npm/dist/npm/vitest.js";

test("shared imports expose exactly the upstream values and reuse the Vitest implementation", () => {
  expect(Object.keys(compat).sort()).toEqual(Object.keys(upstream).sort());
  for (const [name, value] of Object.entries(compat)) {
    expect(value, name).toBe(Reflect.get(direct, name));
  }
  expect(upstream.oracleRouteOf(compat.oracleFixedSeed(42))).toBe("fixed seed");
  expect(compat.oracleRouteOf(upstream.oracleFixedSeed(42))).toBe("fixed seed");
});
