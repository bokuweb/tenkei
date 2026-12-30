import * as vitest from "./vitest.ts";

// Keep class exports usable as both constructors and instance types.
export {
  OracleCheckpointFailure, OracleDataError, OracleFailureReport, OracleModelError, OracleViolation,
  assertRegisteredOracleProperty, atOracleCheckpoint, configureOracles, createOracleFailureFidelity,
  forwardCut, oracleCalibrationTest, oracleReplayReporter, oracleReplayRequested,
  oracleReplaySkips, oracleReplayTest, oracleRoute, oracleRouteOf, oracleRuns, readOracleRunConfig,
  recordOracleFiniteReplay, recordOracleReplay, scheduleFrom, validateOraclePropertyRegistry,
  withOracleFixedHistories,
} from "./vitest.ts";
export type {
  Calibration, CalibrationHistory, ConstructedHistory, DataScheduler, DeclaredState, EnumeratedHistories,
  FixedHistory, GeneratedHistories, Observation, OracleConfigurationOptions, OracleLaw, OraclePropertyOptions,
  OracleReplayConfig, OracleReplayWitness, OracleRoute, ProbeHistories, ReadonlyHistory, Verdict,
} from "./vitest.ts";

export const {
  differs, oracleFixedSeed, oraclePropertyOptions, oracleRandomParameters, pass, useOracleClock,
  violation, withinTurns,
}: vitest.PortableOracleApi = vitest;

/** Like TanStack Oracles, this entry refuses a law that names no code. */
export const oracleProperty: vitest.PortableOracleApi["oracleProperty"] = options => {
  if (options.owns === undefined) throw new Error(options.id + ": `owns` must be a non-empty literal list of strings");
  vitest.oracleProperty(options);
};
