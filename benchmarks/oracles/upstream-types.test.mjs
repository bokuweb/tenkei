import assert from "node:assert/strict";
import test from "node:test";
import * as tanstack from "@tanstack/oracles/route";
import { createRequire } from "node:module";
import * as tenkei from "../../npm/dist/npm/route.js";

const require = createRequire(import.meta.url);
const routes = [tenkei, tanstack, require("@tanstack/oracles/route"), require("../../npm/dist/npm/route.cjs")];

test("fixed seeds retain their route across packages and parameter copies", () => {
  for (const writer of routes) {
    const parameters = writer.oracleFixedSeed(42, { numRuns: 3 });
    for (const reader of routes) {
      assert.equal(reader.oracleRouteOf({ ...parameters }), "fixed seed");
      assert.equal(reader.oracleRouteOf({ ...parameters, seed: 43 }), "random seed");
      assert.equal(reader.oracleRouteOf({ ...parameters, path: "0:2" }), "fixed history");
    }
  }
  const legacy = Symbol.for("tenkei.fixed-seed");
  assert.equal(tenkei.oracleRouteOf({ seed: 42, [legacy]: 42 }), "fixed seed");
  assert.equal(tenkei.oracleFixedSeed(42)[legacy], 42);
});
