import * as api from "../../npm/dist/npm/vitest.js";
import * as upstream from "@tanstack/oracles";
import type { RunDetails } from "fast-check";

// The private unique symbols differ across packages. Check the public
// parameters and route result here and the marker itself in the runtime test.
export const functions: Omit<typeof upstream, "oracleFixedSeed"> = api;
const fixed = api.oracleFixedSeed(42, { numRuns: 3 });
export const route: upstream.OracleRoute = upstream.oracleRouteOf(fixed);
export const runs: number = fixed.numRuns;

declare const config: api.OracleReplayConfig;
declare const witness: api.OracleReplayWitness;
declare const generated: api.GeneratedHistories<number>;
declare const options: api.OraclePropertyOptions<number, string>;
export const replay: upstream.OracleReplayConfig = config;
export const result: upstream.OracleReplayWitness = witness;
export const histories: upstream.GeneratedHistories<number> = generated;
export const property: upstream.OraclePropertyOptions<number, string> = options;

declare const details: RunDetails<[number]>;
api.recordOracleReplay<[number]>("example", details);
const report = api.oracleReplayReporter("example", 42, "0");
report.reporter?.<[number]>(details);
report.asyncReporter?.<[number]>(details);
