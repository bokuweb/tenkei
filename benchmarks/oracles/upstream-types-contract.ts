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

type ReverseMismatch = { [K in Exclude<keyof typeof upstream, "oracleFixedSeed">]:
  typeof upstream[K] extends typeof api[K] ? never : K
}[Exclude<keyof typeof upstream, "oracleFixedSeed">];
// Tenkei-specific refinements and additional accepted input shapes.
type Extended = "violation" | "differs" | "withinTurns" | "oracleProperty" | "useOracleClock"
  | "pass" | "oracleRandomParameters" | "oraclePropertyOptions";
export const reverse: Record<Exclude<ReverseMismatch, Extended>, true> = {};
export const reverseReplay: api.OracleReplayConfig = replay;
export const reverseResult: api.OracleReplayWitness = result;
export const reverseHistories: api.GeneratedHistories<number> = histories;
export const reverseProperty: api.OraclePropertyOptions<number, string> = property;

type Adapter = {
  Calibration: api.Calibration<number, string>;
  CalibrationHistory: api.CalibrationHistory;
  ConstructedHistory: api.ConstructedHistory<number>;
  DataScheduler: api.DataScheduler;
  DeclaredState: api.DeclaredState;
  EnumeratedHistories: api.EnumeratedHistories<number>;
  FixedHistory: api.FixedHistory<number>;
  GeneratedHistories: api.GeneratedHistories<number>;
  Observation: api.Observation;
  OracleCheckpointFailure: api.OracleCheckpointFailure;
  OracleConfigurationOptions: api.OracleConfigurationOptions;
  OracleDataError: api.OracleDataError;
  OracleFailureReport: api.OracleFailureReport;
  OracleLaw: api.OracleLaw;
  OracleModelError: api.OracleModelError;
  OraclePropertyOptions: api.OraclePropertyOptions<number, string>;
  OracleReplayConfig: api.OracleReplayConfig;
  OracleReplayWitness: api.OracleReplayWitness;
  OracleRoute: api.OracleRoute;
  OracleViolation: api.OracleViolation;
  ProbeHistories: api.ProbeHistories;
  ReadonlyHistory: api.ReadonlyHistory<{ values: number[] }>;
  Verdict: api.Verdict;
};
type Reference = {
  Calibration: upstream.Calibration<number, string>;
  CalibrationHistory: upstream.CalibrationHistory;
  ConstructedHistory: upstream.ConstructedHistory<number>;
  DataScheduler: upstream.DataScheduler;
  DeclaredState: upstream.DeclaredState;
  EnumeratedHistories: upstream.EnumeratedHistories<number>;
  FixedHistory: upstream.FixedHistory<number>;
  GeneratedHistories: upstream.GeneratedHistories<number>;
  Observation: upstream.Observation;
  OracleCheckpointFailure: upstream.OracleCheckpointFailure;
  OracleConfigurationOptions: upstream.OracleConfigurationOptions;
  OracleDataError: upstream.OracleDataError;
  OracleFailureReport: upstream.OracleFailureReport;
  OracleLaw: upstream.OracleLaw;
  OracleModelError: upstream.OracleModelError;
  OraclePropertyOptions: upstream.OraclePropertyOptions<number, string>;
  OracleReplayConfig: upstream.OracleReplayConfig;
  OracleReplayWitness: upstream.OracleReplayWitness;
  OracleRoute: upstream.OracleRoute;
  OracleViolation: upstream.OracleViolation;
  ProbeHistories: upstream.ProbeHistories;
  ReadonlyHistory: upstream.ReadonlyHistory<{ values: number[] }>;
  Verdict: upstream.Verdict;
};
declare const adapter: Adapter;
declare const reference: Reference;
export const toReference: Reference = adapter;
export const toAdapter: Adapter = reference;
