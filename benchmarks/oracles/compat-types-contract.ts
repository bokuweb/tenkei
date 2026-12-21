import * as api from "../../npm/dist/npm/compat.js";
import * as upstream from "@tanstack/oracles";

// The shared entry has no Tenkei-only values. The two fixed-seed markers
// use private unique symbols, so exercise their common parameters both ways.
export const reverse: typeof api = upstream;
export const forward: Omit<typeof upstream, "oracleFixedSeed"> = api;
const fixed = upstream.oracleFixedSeed(42, { numRuns: 3 });
export const route: api.OracleRoute = api.oracleRouteOf(fixed);
export const runs: number = fixed.numRuns;
